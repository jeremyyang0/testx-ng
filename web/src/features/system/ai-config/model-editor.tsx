import { useEffect, useMemo, useState, type FormEvent } from 'react'
import {
  ChevronDown,
  CircleCheck,
  CircleX,
  Copy,
  Info,
  LoaderCircle,
  Plus,
  Trash2,
  Zap,
} from 'lucide-react'
import { toast } from 'sonner'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardAction, CardContent, CardDescription, CardFooter, CardHeader, CardTitle } from '@/components/ui/card'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { Field, FieldContent, FieldDescription, FieldGroup, FieldLabel, FieldTitle } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { RadioGroup, RadioGroupItem } from '@/components/ui/radio-group'
import { Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Textarea } from '@/components/ui/textarea'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { cn } from '@/lib/utils'
import { aiApi } from '@/features/ai/api'
import {
  ALL_THINKING_LEVELS,
  THINKING_LEVEL_META,
  normalizeDefaultThinkingLevel,
  normalizeThinkingLevels,
  type ThinkingLevelKey,
} from '@/features/ai/thinking'
import type { AiModelRecord, ProviderPreset } from '@/features/ai/types'
import { EditorSection, ProviderLogo, SwitchField } from './model-card'
import {
  COMPAT_SWITCHES,
  MAX_ENDPOINTS,
  MAX_TOKENS_FIELD_OPTIONS,
  MODEL_TYPE_HINTS,
  MODEL_TYPE_LABELS,
  SAMPLING_FIELDS,
  STRATEGY_LABELS,
  THINKING_FORMAT_OPTIONS,
  WIRE_LABELS,
  applyPreset,
  draftFromRow,
  draftToPayload,
  emptyDraft,
  emptyEndpoint,
  formatLatency,
  formatTokens,
  type Compat,
  type EndpointDraft,
  type EndpointStrategy,
  type ModelDraft,
  type ModelType,
  type ProbeResult,
  type WireApi,
} from './model-config'

export type EditorTarget = { mode: 'create' } | { mode: 'edit' | 'copy'; row: AiModelRecord }

const TITLES = {
  create: '新增 AI 模型',
  edit: '编辑 AI 模型',
  copy: '复制 AI 模型',
} as const

const SAVE_LABELS = {
  create: '保存模型',
  edit: '保存修改',
  copy: '创建副本',
} as const

const STRATEGIES: { value: EndpointStrategy; title: string; description: string }[] = [
  { value: 'failover', title: '按顺序故障切换', description: '主端点优先，失败后自动冷却并切换备用' },
  { value: 'balanced', title: '负载均衡', description: '按在途请求数均匀分配到全部健康端点' },
]

function PreviewRow({ label, value, mono = false }: { label: string; value?: string | null; mono?: boolean }) {
  if (!value) return null
  return (
    <div className="grid grid-cols-[5.5rem_minmax(0,1fr)] gap-2 text-xs">
      <dt className="text-muted-foreground">{label}</dt>
      <dd className={mono ? 'font-mono break-all' : 'break-words'}>{value}</dd>
    </div>
  )
}

function BackupRow({
  index,
  endpoint,
  copying,
  onChange,
  onRemove,
}: {
  index: number
  endpoint: EndpointDraft
  copying: boolean
  onChange: (patch: Partial<EndpointDraft>) => void
  onRemove: () => void
}) {
  const sameUrl = endpoint.url.trim() === endpoint.saved_url
  const keyHint =
    endpoint.has_api_key && sameUrl
      ? copying
        ? '沿用来源 · 可填写新密钥'
        : '已配置 · 留空保留'
      : '留空使用主端点密钥'

  return (
    <li className="flex flex-col gap-2.5 rounded-lg border p-3">
      <div className="flex items-center gap-2">
        <Badge variant="outline" className="shrink-0">
          备 {index}
        </Badge>
        <Input
          type="url"
          inputMode="url"
          className="min-w-0 font-mono text-xs"
          placeholder="https://backup.example.com/v1"
          value={endpoint.url}
          onChange={(e) => onChange({ url: e.target.value })}
        />
        <Button
          type="button"
          variant="ghost"
          size="icon-sm"
          aria-label={`移除备用 ${index}`}
          onClick={onRemove}
        >
          <Trash2 className="size-4" />
        </Button>
      </div>
      <div className="grid gap-2 sm:grid-cols-2">
        <Input
          type="password"
          autoComplete="new-password"
          placeholder={keyHint}
          value={endpoint.api_key}
          onChange={(e) => onChange({ api_key: e.target.value })}
        />
        <Input
          placeholder={`端点备注（默认：备用 ${index}）`}
          value={endpoint.label}
          onChange={(e) => onChange({ label: e.target.value })}
        />
      </div>
    </li>
  )
}

export function ModelEditor({
  target,
  open,
  presets,
  takenNames,
  onClose,
  onSaved,
}: {
  target: EditorTarget
  open: boolean
  presets: ProviderPreset[]
  takenNames: string[]
  onClose: () => void
  onSaved: () => void
}) {
  const findPreset = (key: string) =>
    presets.find((p) => p.key === key) || presets.find((p) => p.key === 'custom') || presets[0]

  const [initial] = useState<ModelDraft>(() =>
    target.mode === 'create'
      ? emptyDraft(findPreset('openai'))
      : draftFromRow(target.row, target.mode, takenNames),
  )
  const [form, setForm] = useState<ModelDraft>(initial)
  const [saving, setSaving] = useState(false)
  const [advancedOpen, setAdvancedOpen] = useState(false)
  const [discarding, setDiscarding] = useState(false)
  const [probing, setProbing] = useState(false)
  const [probeResult, setProbeResult] = useState<ProbeResult | null>(null)
  const [resolveData, setResolveData] = useState<Record<string, unknown> | null>(null)
  const [resolving, setResolving] = useState(false)

  const dirty = useMemo(() => JSON.stringify(form) !== JSON.stringify(initial), [form, initial])
  const copying = target.mode === 'copy'
  const chat = form.model_type === 'chat'
  const responses = form.wire_api === 'responses'
  const currentPreset = findPreset(form.provider)

  const set = <K extends keyof ModelDraft>(key: K, value: ModelDraft[K]) =>
    setForm((draft) => ({ ...draft, [key]: value }))
  const setCompat = <K extends keyof Compat>(key: K, value: Compat[K]) =>
    setForm((draft) => ({ ...draft, compat: { ...draft.compat, [key]: value } }))

  // 实时计算调用方式预览
  useEffect(() => {
    if (!open) return
    let cancelled = false
    const timer = window.setTimeout(() => {
      setResolving(true)
      let extra: Record<string, unknown> = {}
      try {
        const parsed = JSON.parse(form.extra_body.trim() || '{}')
        if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
          extra = parsed as Record<string, unknown>
        }
      } catch {
        // ignore invalid json during typing
      }
      void aiApi
        .resolveModelPreview({
          provider: form.provider,
          model_type: form.model_type,
          wire_api: form.wire_api,
          base_url: form.base_url,
          model_id: form.model_id,
          compat: form.compat,
          request_overrides: extra,
          thinking_prefill: form.thinking_prefill,
        })
        .then((res) => {
          if (!cancelled) setResolveData(res)
        })
        .catch(() => {})
        .finally(() => {
          if (!cancelled) setResolving(false)
        })
    }, 220)
    return () => {
      cancelled = true
      window.clearTimeout(timer)
    }
  }, [
    open,
    form.provider,
    form.model_type,
    form.wire_api,
    form.base_url,
    form.model_id,
    form.compat,
    form.extra_body,
    form.thinking_prefill,
  ])

  const handlePresetChange = (key: string) => {
    const next = findPreset(key)
    if (!next) return
    setForm((draft) => applyPreset(draft, next, findPreset(draft.provider)))
  }

  const handleTypeChange = (type: ModelType) => {
    setForm((draft) => ({
      ...draft,
      model_type: type,
      is_default: type === 'chat' ? draft.is_default : false,
      supports_images: type === 'chat' ? draft.supports_images : false,
    }))
  }

  const handleWireChange = (wire: WireApi) => {
    setForm((draft) => ({
      ...draft,
      wire_api: wire,
      thinking_prefill: wire === 'responses' ? false : draft.thinking_prefill,
    }))
  }

  const handleProbe = async () => {
    if (!form.base_url.trim()) {
      toast.error('请先填写模型地址')
      return
    }
    if (!form.model_id.trim()) {
      toast.error('请先填写模型标识')
      return
    }
    setProbing(true)
    setProbeResult(null)
    try {
      const res = await aiApi.probeModelDraft({
        existing_model_id: target.mode === 'create' ? undefined : target.row.id,
        provider: form.provider,
        model_type: form.model_type,
        wire_api: form.wire_api,
        base_url: form.base_url.trim(),
        model_id: form.model_id.trim(),
        api_key: form.api_key.trim() || undefined,
        compat: form.compat,
      })
      setProbeResult({ ...res, checked_at: new Date().toISOString() })
      if (res.ok) toast.success(`连通性探测成功（${res.latency_ms} ms）`)
      else toast.error(res.message)
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setProbing(false)
    }
  }

  const requestClose = () => {
    if (dirty && !saving) setDiscarding(true)
    else onClose()
  }

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault()
    let payload: Record<string, unknown>
    try {
      payload = draftToPayload(form)
    } catch (e) {
      toast.error((e as Error).message)
      return
    }
    setSaving(true)
    try {
      if (target.mode === 'edit') {
        await aiApi.updateModel(target.row.id, payload)
        toast.success('模型配置已保存')
      } else {
        await aiApi.createModel(payload)
        toast.success(target.mode === 'copy' ? '模型已复制' : '模型已创建')
      }
      onSaved()
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setSaving(false)
    }
  }

  const advancedSummary = [
    chat && `上下文 ${formatTokens(form.context_window)}`,
    chat && `输出 ${formatTokens(form.max_tokens)}`,
    form.max_concurrency > 0 ? `并发 ${form.max_concurrency}` : '不限并发',
    `端点 ${1 + form.endpoints.length}${form.endpoints.length ? ` · ${STRATEGY_LABELS[form.endpoint_strategy]}` : ''}`,
  ]
    .filter(Boolean)
    .join(' · ')

  const keyHint = form.saved_key
    ? copying
      ? '留空需重新填写新密钥（副本不复制原密钥）'
      : '已加密保存 · 留空保留原密钥'
    : '输入 API Key（AES-256-GCM 加密落库）'

  const noBackup = form.endpoints.length === 0
  const targetUrl = typeof resolveData?.target_url === 'string' ? resolveData.target_url : ''
  const effCompat = (resolveData?.compat || form.compat) as Record<string, unknown>
  const protocolLabel =
    form.model_type === 'embedding'
      ? 'OpenAI Embeddings'
      : form.model_type === 'rerank'
        ? 'Rerank'
        : responses
          ? 'OpenAI Responses'
          : 'OpenAI Chat Completions'

  return (
    <>
      <Sheet
        open={open}
        onOpenChange={(next) => {
          if (!next) requestClose()
        }}
      >
        <SheetContent className="editor-sheet ai-model-sheet p-0">
          <SheetHeader className="border-b px-6 py-4">
            <SheetTitle>{TITLES[target.mode]}</SheetTitle>
            <SheetDescription className="sr-only">{TITLES[target.mode]}</SheetDescription>
          </SheetHeader>

          <div className="editor-body">
            <form noValidate onSubmit={handleSubmit} className="ai-editor-form">
              {target.mode === 'copy' && (
                <Alert>
                  <Copy />
                  <AlertTitle>复制自“{target.row.name}”</AlertTitle>
                  <AlertDescription>
                    沿用基础与高级参数配置，副本不会自动成为默认模型；如上游需要鉴权请重新填写 API Key。
                  </AlertDescription>
                </Alert>
              )}

              {/* 01 模型类型 */}
              <EditorSection index="01" title="模型类型">
                <ToggleGroup
                  type="single"
                  variant="outline"
                  aria-label="模型类型"
                  className="ai-type-picker"
                  value={form.model_type}
                  onValueChange={(value) => value && handleTypeChange(value as ModelType)}
                >
                  {(['chat', 'embedding', 'rerank'] as ModelType[]).map((type) => (
                    <ToggleGroupItem
                      key={type}
                      value={type}
                      aria-label={MODEL_TYPE_LABELS[type]}
                      className="ai-type-option"
                    >
                      <span className="text-sm font-medium">{MODEL_TYPE_LABELS[type]}</span>
                      <span className="text-xs font-normal text-muted-foreground">
                        {MODEL_TYPE_HINTS[type]}
                      </span>
                    </ToggleGroupItem>
                  ))}
                </ToggleGroup>
              </EditorSection>

              {/* 02 接入配置 */}
              <EditorSection index="02" title="接入配置">
                <FieldGroup className="form-grid">
                  <Field className="sm:col-span-2">
                    <FieldLabel>服务商预设</FieldLabel>
                    <Select value={form.provider} onValueChange={handlePresetChange}>
                      <SelectTrigger className="h-10 w-full min-w-0">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectGroup>
                          {presets.map((p) => (
                            <SelectItem key={p.key} value={p.key}>
                              <span className="inline-flex items-center gap-2">
                                <ProviderLogo label={p.label} small />
                                <span>{p.label}</span>
                              </span>
                            </SelectItem>
                          ))}
                        </SelectGroup>
                      </SelectContent>
                    </Select>
                    {currentPreset?.note && <FieldDescription>{currentPreset.note}</FieldDescription>}
                  </Field>

                  <Field className="sm:col-span-2">
                    <FieldLabel>模型标识（model_id）</FieldLabel>
                    <Input
                      className="font-mono"
                      placeholder={
                        chat
                          ? '例如 gpt-4o-mini / deepseek-reasoner / qwen3-coder-plus'
                          : form.model_type === 'embedding'
                            ? '例如 text-embedding-v4'
                            : '例如 bge-reranker-v2-m3'
                      }
                      value={form.model_id}
                      onChange={(e) => set('model_id', e.target.value)}
                    />
                  </Field>

                  <Field>
                    <FieldLabel>配置名称</FieldLabel>
                    <Input
                      placeholder="在平台中显示的名称，如 DeepSeek-R1 内网"
                      value={form.name}
                      onChange={(e) => set('name', e.target.value)}
                    />
                  </Field>

                  {chat ? (
                    <Field>
                      <FieldTitle>上游协议</FieldTitle>
                      <ToggleGroup
                        type="single"
                        variant="outline"
                        spacing={0}
                        aria-label="上游协议"
                        className="w-full"
                        value={form.wire_api}
                        onValueChange={(value) => value && handleWireChange(value as WireApi)}
                      >
                        {(Object.keys(WIRE_LABELS) as WireApi[]).map((wire) => (
                          <ToggleGroupItem key={wire} value={wire} className="flex-1">
                            {WIRE_LABELS[wire]}
                          </ToggleGroupItem>
                        ))}
                      </ToggleGroup>
                    </Field>
                  ) : (
                    <div aria-hidden="true" />
                  )}

                  <Field className="sm:col-span-2">
                    <FieldLabel>模型地址（Base URL）</FieldLabel>
                    <Input
                      type="url"
                      inputMode="url"
                      className="font-mono text-xs"
                      placeholder={currentPreset?.base_url || 'https://api.example.com/v1'}
                      value={form.base_url}
                      onChange={(e) => set('base_url', e.target.value)}
                    />
                    <FieldDescription>
                      填写到版本路径（如 /v1），平台自动按协议拼接
                      {chat
                        ? ' /chat/completions 或 /responses'
                        : form.model_type === 'embedding'
                          ? ' /embeddings'
                          : ' /rerank'}
                      。
                    </FieldDescription>
                  </Field>

                  <Field className="sm:col-span-2">
                    <FieldLabel>API Key</FieldLabel>
                    <Input
                      type="password"
                      autoComplete="new-password"
                      placeholder={keyHint}
                      value={form.api_key}
                      onChange={(e) => set('api_key', e.target.value)}
                    />
                  </Field>
                </FieldGroup>

                <FieldGroup className="form-grid ai-capability-grid">
                  {chat && (
                    <SwitchField
                      label="支持视觉"
                      checked={form.supports_images}
                      onChange={(v) => set('supports_images', v)}
                      hint="开启后可直接理解测试机截屏与上传图片"
                    />
                  )}
                  <SwitchField
                    label="启用模型"
                    checked={form.is_enabled}
                    onChange={(v) => set('is_enabled', v)}
                    hint="停用后不会出现在智测模型列表中"
                  />
                  {chat && (
                    <SwitchField
                      label="设为对话默认模型"
                      checked={form.is_default}
                      disabled={copying}
                      onChange={(v) => set('is_default', v)}
                      hint={copying ? '副本不会成为默认模型' : '新会话默认使用该模型'}
                    />
                  )}
                  {chat && (
                    <SwitchField
                      label="支持思考推理"
                      checked={form.supports_reasoning}
                      onChange={(v) =>
                        setForm((draft) => {
                          const nextLevels = v
                            ? normalizeThinkingLevels(
                                draft.thinking_levels.filter((x) => x !== 'off').length
                                  ? draft.thinking_levels
                                  : currentPreset?.thinking_levels,
                                true,
                              )
                            : (['off'] as ThinkingLevelKey[])
                          return {
                            ...draft,
                            supports_reasoning: v,
                            thinking_levels: nextLevels,
                            default_thinking_level: normalizeDefaultThinkingLevel(
                              draft.default_thinking_level,
                              nextLevels,
                              v,
                            ),
                          }
                        })
                      }
                      hint="关闭后不向上游发送思考强度参数"
                    />
                  )}
                </FieldGroup>

                {chat && form.supports_reasoning && (
                  <div
                    className="flex flex-col gap-3 rounded-lg border bg-muted/25 p-3.5"
                    data-testid="model-thinking-config"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div>
                        <p className="text-sm font-medium">模型思考强度配置</p>
                        <p className="text-xs text-muted-foreground">
                          勾选该模型支持切换的思考档位，对话工具栏仅展示已勾选的档位。
                        </p>
                      </div>
                      <Badge variant="outline" className="font-mono text-[11px]">
                        已选 {form.thinking_levels.length} 档
                      </Badge>
                    </div>
                    <div className="flex flex-wrap gap-1.5">
                      {ALL_THINKING_LEVELS.map((lvl) => {
                        const checked = form.thinking_levels.includes(lvl)
                        const meta = THINKING_LEVEL_META[lvl]
                        return (
                          <button
                            key={lvl}
                            type="button"
                            aria-pressed={checked}
                            title={meta.description}
                            onClick={() =>
                              setForm((draft) => {
                                const exists = draft.thinking_levels.includes(lvl)
                                if (exists && draft.thinking_levels.length <= 1) {
                                  toast.info('至少保留 1 个可用思考强度档位')
                                  return draft
                                }
                                const nextRaw = exists
                                  ? draft.thinking_levels.filter((x) => x !== lvl)
                                  : [...draft.thinking_levels, lvl]
                                const nextLevels = normalizeThinkingLevels(nextRaw, true)
                                return {
                                  ...draft,
                                  thinking_levels: nextLevels,
                                  default_thinking_level: normalizeDefaultThinkingLevel(
                                    draft.default_thinking_level,
                                    nextLevels,
                                    true,
                                  ),
                                }
                              })
                            }
                            className={cn(
                              'inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1.5 text-xs transition-colors',
                              checked
                                ? 'border-primary/45 bg-primary/10 font-medium text-foreground'
                                : 'border-border bg-background text-muted-foreground hover:bg-muted/60 hover:text-foreground',
                            )}
                          >
                            <span>{meta.compactLabel}</span>
                            <span className="text-[11px] opacity-75">{meta.label}</span>
                          </button>
                        )
                      })}
                    </div>
                    <Field className="sm:max-w-xs">
                      <FieldLabel>该模型默认思考强度</FieldLabel>
                      <Select
                        value={form.default_thinking_level}
                        onValueChange={(v) => set('default_thinking_level', v as ThinkingLevelKey)}
                      >
                        <SelectTrigger className="w-full">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          {form.thinking_levels.map((lvl) => (
                            <SelectItem key={lvl} value={lvl}>
                              {THINKING_LEVEL_META[lvl].menuLabel}
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                    </Field>
                  </div>
                )}
              </EditorSection>

              {/* 03 实际调用方式 + 连通性测试 */}
              <EditorSection index="03" title="实际调用方式">
                <div className="ai-call-preview" role="region" aria-label="实际调用方式">
                  <div className="ai-call-column">
                    <div className="flex items-center gap-2">
                      <span className="text-sm font-medium">平台网关</span>
                      <span className="text-xs text-muted-foreground">
                        {chat ? '智测对话、伴随小测、工具调用' : '向量/重排接口'}
                      </span>
                      {resolving && (
                        <LoaderCircle className="ms-auto size-3.5 animate-spin text-muted-foreground" />
                      )}
                    </div>
                    <dl className="flex flex-col gap-1.5">
                      <PreviewRow label="协议" value={protocolLabel} />
                      <PreviewRow
                        label="请求地址"
                        value={targetUrl || '填写模型地址后显示'}
                        mono={Boolean(targetUrl)}
                      />
                      {chat && (
                        <PreviewRow
                          label="思考参数"
                          value={
                            !form.supports_reasoning
                              ? '不发送'
                              : responses
                                ? '原生 reasoning'
                                : String(effCompat.thinking_format || 'openai')
                          }
                          mono
                        />
                      )}
                      {chat && form.supports_reasoning && (
                        <PreviewRow
                          label="可选强度"
                          value={`${form.thinking_levels
                            .map((lvl) => THINKING_LEVEL_META[lvl].compactLabel)
                            .join(' / ')}（默认 ${THINKING_LEVEL_META[form.default_thinking_level]?.compactLabel ?? form.default_thinking_level}）`}
                        />
                      )}
                      {chat && (
                        <PreviewRow
                          label="输出字段"
                          value={responses ? 'max_output_tokens' : String(effCompat.max_tokens_field || 'max_tokens')}
                          mono
                        />
                      )}
                    </dl>
                  </div>
                  <div className="ai-call-column">
                    <div className="flex items-center gap-2">
                      <span className="text-sm font-medium">端点与调度</span>
                      <span className="text-xs text-muted-foreground">内置 Rust Model Gateway</span>
                    </div>
                    <dl className="flex flex-col gap-1.5">
                      <PreviewRow
                        label="端点数量"
                        value={`共 ${1 + form.endpoints.length} 个（${STRATEGY_LABELS[form.endpoint_strategy]}）`}
                      />
                      <PreviewRow
                        label="流式思考"
                        value={form.thinking_prefill ? '开启正文 Prefill 归一化' : '标准 reasoning_content / <think>'}
                      />
                      <PreviewRow label="说明" value={currentPreset?.note || '兼容 OpenAI 标准接口'} />
                    </dl>
                  </div>
                </div>

                <Card size="sm" aria-label="连接测试" role="region">
                  <CardHeader>
                    <CardTitle>测试连接</CardTitle>
                    <CardDescription>按表单当前内容发起纯内存探测，未保存密钥不会入库</CardDescription>
                    <CardAction>
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        disabled={probing || !form.base_url.trim() || !form.model_id.trim()}
                        onClick={() => void handleProbe()}
                      >
                        {probing ? (
                          <LoaderCircle className="animate-spin" data-icon="inline-start" />
                        ) : (
                          <Zap data-icon="inline-start" />
                        )}
                        {probeResult ? '重新测试' : '测试连接'}
                      </Button>
                    </CardAction>
                  </CardHeader>
                  <CardContent className="flex flex-col gap-3">
                    {probing && (
                      <p className="flex items-center gap-2 text-sm text-muted-foreground">
                        <LoaderCircle className="size-4 animate-spin" />
                        正在向目标端点发送轻量探测请求…
                      </p>
                    )}
                    {probeResult ? (
                      <div
                        className={cn(
                          'flex items-start justify-between gap-3 rounded-md border px-3 py-2.5',
                          !probeResult.ok && 'border-dashed border-destructive/50',
                        )}
                      >
                        <div className="flex min-w-0 items-start gap-2">
                          {probeResult.ok ? (
                            <CircleCheck className="mt-0.5 size-4 shrink-0 text-success" />
                          ) : (
                            <CircleX className="mt-0.5 size-4 shrink-0 text-destructive" />
                          )}
                          <div className="min-w-0">
                            <p className="text-sm font-medium">{probeResult.message}</p>
                            {probeResult.reply_preview && (
                              <p className="mt-0.5 font-mono text-xs text-muted-foreground">
                                返回片段：{probeResult.reply_preview}
                              </p>
                            )}
                          </div>
                        </div>
                        <span className="shrink-0 font-mono text-xs text-muted-foreground">
                          HTTP {probeResult.status_code} · {formatLatency(probeResult.latency_ms)}
                        </span>
                      </div>
                    ) : (
                      !probing && (
                        <p className="text-sm text-muted-foreground">
                          填写模型地址、模型标识和 API Key 后点击“测试连接”验证连通性。
                        </p>
                      )
                    )}
                  </CardContent>
                  <CardFooter>
                    <p className="text-xs text-muted-foreground">
                      编辑已有模型时若留空 API Key，探测会自动使用数据库中已加密的密钥。
                    </p>
                  </CardFooter>
                </Card>
              </EditorSection>

              {/* 04 高级选项（默认折叠） */}
              <section>
                <Collapsible open={advancedOpen} onOpenChange={setAdvancedOpen} className="rounded-lg border">
                  <CollapsibleTrigger asChild>
                    <Button type="button" variant="ghost" className="h-auto w-full justify-start gap-3 px-4 py-3">
                      <span className="font-mono text-xs text-muted-foreground">04</span>
                      <span>高级选项</span>
                      <span className="min-w-0 flex-1 truncate text-left font-normal text-muted-foreground">
                        {advancedSummary}
                      </span>
                      <ChevronDown className={cn('transition-transform', advancedOpen && 'rotate-180')} />
                    </Button>
                  </CollapsibleTrigger>
                  <CollapsibleContent>
                    <div className="flex flex-col gap-6 border-t p-4">
                      {/* 限额与计价 */}
                      <EditorSection title={chat ? '限额与计价' : '限额'}>
                        <FieldGroup className="form-grid">
                          {chat && (
                            <>
                              <Field>
                                <FieldLabel>上下文窗口</FieldLabel>
                                <Input
                                  type="number"
                                  min={2048}
                                  value={form.context_window}
                                  onChange={(e) => set('context_window', Number(e.target.value))}
                                />
                              </Field>
                              <Field>
                                <FieldLabel>最大输出 Token</FieldLabel>
                                <Input
                                  type="number"
                                  min={256}
                                  value={form.max_tokens}
                                  onChange={(e) => set('max_tokens', Number(e.target.value))}
                                />
                              </Field>
                            </>
                          )}
                          <Field>
                            <FieldLabel>模型并发上限（0 表示不限）</FieldLabel>
                            <Input
                              type="number"
                              min={0}
                              value={form.max_concurrency}
                              onChange={(e) => set('max_concurrency', Number(e.target.value))}
                            />
                          </Field>
                          {chat && (
                            <SwitchField
                              label="启用正文思考预填充"
                              checked={form.thinking_prefill}
                              disabled={responses}
                              onChange={(v) => set('thinking_prefill', v)}
                              hint={
                                responses
                                  ? 'Responses 协议使用原生 reasoning，不支持预填充'
                                  : '用于 vLLM / SGLang 省略 <think> 开标签的场景'
                              }
                            />
                          )}
                          <Field>
                            <FieldLabel>输入单价（USD / 1M tokens）</FieldLabel>
                            <Input
                              inputMode="decimal"
                              placeholder="0（可选，用于用量估算）"
                              value={form.input_price_per_1m}
                              onChange={(e) => set('input_price_per_1m', e.target.value)}
                            />
                          </Field>
                          <Field>
                            <FieldLabel>输出单价（USD / 1M tokens）</FieldLabel>
                            <Input
                              inputMode="decimal"
                              placeholder="0（可选，用于用量估算）"
                              value={form.output_price_per_1m}
                              onChange={(e) => set('output_price_per_1m', e.target.value)}
                            />
                          </Field>
                        </FieldGroup>
                      </EditorSection>

                      {/* 备用端点与策略 */}
                      <EditorSection title="备用端点与调度策略">
                        {form.endpoints.length > 0 && (
                          <ul className="flex flex-col gap-2" aria-label="备用端点">
                            {form.endpoints.map((ep, idx) => (
                              <BackupRow
                                key={ep.uid}
                                index={idx + 1}
                                endpoint={ep}
                                copying={copying}
                                onChange={(patch) =>
                                  setForm((draft) => ({
                                    ...draft,
                                    endpoints: draft.endpoints.map((item) =>
                                      item.uid === ep.uid ? { ...item, ...patch } : item,
                                    ),
                                  }))
                                }
                                onRemove={() =>
                                  setForm((draft) => ({
                                    ...draft,
                                    endpoints: draft.endpoints.filter((item) => item.uid !== ep.uid),
                                  }))
                                }
                              />
                            ))}
                          </ul>
                        )}
                        <div>
                          <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            disabled={form.endpoints.length >= MAX_ENDPOINTS}
                            onClick={() =>
                              setForm((draft) => ({
                                ...draft,
                                endpoints: [...draft.endpoints, emptyEndpoint()],
                              }))
                            }
                          >
                            <Plus data-icon="inline-start" />
                            添加备用端点
                          </Button>
                        </div>

                        <Field>
                          <FieldTitle>多端点调度策略</FieldTitle>
                          <RadioGroup
                            className="grid gap-3 sm:grid-cols-2"
                            value={form.endpoint_strategy}
                            onValueChange={(v) => set('endpoint_strategy', v as EndpointStrategy)}
                          >
                            {STRATEGIES.map((item) => (
                              <FieldLabel key={item.value} htmlFor={`strategy-${item.value}`}>
                                <Field orientation="horizontal" data-disabled={noBackup || undefined}>
                                  <FieldContent>
                                    <FieldTitle>{item.title}</FieldTitle>
                                    <FieldDescription>{item.description}</FieldDescription>
                                  </FieldContent>
                                  <RadioGroupItem
                                    value={item.value}
                                    id={`strategy-${item.value}`}
                                    disabled={noBackup}
                                  />
                                </Field>
                              </FieldLabel>
                            ))}
                          </RadioGroup>
                          {noBackup && (
                            <FieldDescription>添加备用端点后，多端点调度与自动故障冷却才会生效。</FieldDescription>
                          )}
                        </Field>
                      </EditorSection>

                      {/* 兼容性 */}
                      {chat && (
                        <EditorSection title="兼容性">
                          {responses && (
                            <Alert>
                              <Info />
                              <AlertTitle>Responses 协议</AlertTitle>
                              <AlertDescription>
                                网关自动使用 max_output_tokens 与原生 reasoning，仅 developer 角色开关生效。
                              </AlertDescription>
                            </Alert>
                          )}
                          <FieldGroup className="form-grid">
                            <Field>
                              <FieldLabel>思考参数格式</FieldLabel>
                              <Select
                                value={form.compat.thinking_format}
                                disabled={responses}
                                onValueChange={(v) => setCompat('thinking_format', v)}
                              >
                                <SelectTrigger className="w-full">
                                  <SelectValue />
                                </SelectTrigger>
                                <SelectContent>
                                  {THINKING_FORMAT_OPTIONS.map((opt) => (
                                    <SelectItem key={opt.value} value={opt.value}>
                                      {opt.label}
                                    </SelectItem>
                                  ))}
                                </SelectContent>
                              </Select>
                            </Field>
                            <Field>
                              <FieldLabel>最大输出字段</FieldLabel>
                              <Select
                                value={form.compat.max_tokens_field}
                                disabled={responses}
                                onValueChange={(v) => setCompat('max_tokens_field', v)}
                              >
                                <SelectTrigger className="w-full">
                                  <SelectValue />
                                </SelectTrigger>
                                <SelectContent>
                                  {MAX_TOKENS_FIELD_OPTIONS.map((opt) => (
                                    <SelectItem key={opt.value} value={opt.value}>
                                      {opt.label}
                                    </SelectItem>
                                  ))}
                                </SelectContent>
                              </Select>
                            </Field>
                            {COMPAT_SWITCHES.map((sw) => (
                              <SwitchField
                                key={sw.key}
                                label={sw.label}
                                checked={form.compat[sw.key]}
                                disabled={responses && sw.key !== 'supports_developer_role'}
                                onChange={(v) => setCompat(sw.key, v)}
                              />
                            ))}
                          </FieldGroup>
                        </EditorSection>
                      )}

                      {/* 请求参数覆盖 */}
                      {chat && (
                        <EditorSection title="请求参数覆盖">
                          <FieldGroup className="form-grid">
                            {SAMPLING_FIELDS.map((field) => {
                              const unsupported = responses && !field.responses
                              return (
                                <Field key={field.key} data-disabled={unsupported || undefined}>
                                  <FieldLabel className="font-mono text-xs">{field.key}</FieldLabel>
                                  <Input
                                    inputMode="decimal"
                                    placeholder={`不覆盖（${field.min} 到 ${field.max}）`}
                                    disabled={unsupported}
                                    value={form[field.key]}
                                    onChange={(e) => set(field.key, e.target.value)}
                                  />
                                  {unsupported && (
                                    <FieldDescription>Responses 协议不支持此参数</FieldDescription>
                                  )}
                                </Field>
                              )
                            })}
                          </FieldGroup>
                          <Field>
                            <FieldLabel>自定义请求体 JSON</FieldLabel>
                            <Textarea
                              className="font-mono text-xs"
                              rows={4}
                              placeholder={'{"top_k": 20, "repetition_penalty": 1.05}'}
                              value={form.extra_body}
                              onChange={(e) => set('extra_body', e.target.value)}
                            />
                            <FieldDescription>
                              网关转发前合并；model、messages、tools、stream 等锁定字段会被自动过滤。
                            </FieldDescription>
                          </Field>
                        </EditorSection>
                      )}
                    </div>
                  </CollapsibleContent>
                </Collapsible>
              </section>

              <div className="ai-editor-actions">
                <Button type="button" variant="outline" onClick={requestClose}>
                  取消
                </Button>
                <Button type="submit" disabled={saving}>
                  {saving && <LoaderCircle className="animate-spin" data-icon="inline-start" />}
                  {SAVE_LABELS[target.mode]}
                </Button>
              </div>
            </form>
          </div>
        </SheetContent>
      </Sheet>

      <AlertDialog open={discarding} onOpenChange={setDiscarding}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>放弃未保存的修改？</AlertDialogTitle>
            <AlertDialogDescription>关闭后，表单里已修改的内容不会保留。</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>继续编辑</AlertDialogCancel>
            <Button
              variant="destructive"
              onClick={() => {
                setDiscarding(false)
                onClose()
              }}
            >
              放弃修改
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}
