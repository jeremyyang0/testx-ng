import { useEffect, useState, type FormEvent } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { LoaderCircle, Save, Zap } from 'lucide-react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Field, FieldDescription, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import type { AiModelRecord } from '@/features/ai/types'
import { knowledgeApi } from '@/features/knowledge/api'
import { ChunkStrategyFields, DEFAULT_SEPARATORS } from '@/features/knowledge/chunk-strategy-fields'
import type { KbPlatformSettings } from '@/features/knowledge/types'
import { SwitchField } from './model-card'

const NONE_VAL = '__none__'

export function KnowledgeConfigSection({ models }: { models: AiModelRecord[] }) {
  const qc = useQueryClient()
  const settingsQ = useQuery({
    queryKey: ['ai-admin-kb-settings'],
    queryFn: knowledgeApi.getSettings,
  })

  const [form, setForm] = useState<KbPlatformSettings | null>(null)
  const [ocrTokenInput, setOcrTokenInput] = useState('')
  const [clearOcrToken, setClearOcrToken] = useState(false)
  const [saving, setSaving] = useState(false)
  const [testingOcr, setTestingOcr] = useState(false)

  useEffect(() => {
    if (settingsQ.data && !form) setForm(settingsQ.data)
  }, [settingsQ.data, form])

  if (!form) {
    return <p className="text-sm text-muted-foreground">正在加载知识库配置…</p>
  }

  const enabledModels = models.filter((m) => m.is_enabled)
  const embeddingModels = enabledModels.filter((m) => m.model_type === 'embedding')
  const rerankModels = enabledModels.filter((m) => m.model_type === 'rerank')
  const chatModels = enabledModels.filter((m) => m.model_type === 'chat')
  const vlmModels = chatModels.filter((m) => m.supports_images)

  const handleSave = async (e: FormEvent) => {
    e.preventDefault()
    setSaving(true)
    try {
      const saved = await knowledgeApi.saveSettings({
        embedding_model_id: form.embedding_model_id,
        rerank_model_id: form.rerank_model_id,
        vlm_model_id: form.vlm_model_id,
        summary_model_id: form.summary_model_id,
        chat_model_id: form.chat_model_id,
        default_config: form.default_config,
        ocr_parser_url: form.ocr_parser_url,
        ocr_parser_token: ocrTokenInput.trim() || undefined,
        clear_ocr_parser_token: clearOcrToken,
        vlm_pdf_fallback_enabled: form.vlm_pdf_fallback_enabled,
      })
      setForm(saved)
      setOcrTokenInput('')
      setClearOcrToken(false)
      void qc.invalidateQueries({ queryKey: ['ai-admin-kb-settings'] })
      toast.success('知识库平台配置已保存')
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setSaving(false)
    }
  }

  const handleTestOcr = async () => {
    setTestingOcr(true)
    try {
      const res = await knowledgeApi.testOcr({
        ocr_parser_url: form.ocr_parser_url,
        ocr_parser_token: ocrTokenInput.trim() || undefined,
      })
      toast.success(res.message)
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setTestingOcr(false)
    }
  }

  const dc = form.default_config

  return (
    <form onSubmit={handleSave} className="flex flex-col gap-6 pb-16">
      <Card>
        <CardContent className="flex flex-col gap-5 pt-1">
          <div className="flex items-center justify-between gap-2">
            <div>
              <h3 className="text-sm font-semibold">默认模型角色绑定</h3>
              <p className="text-xs text-muted-foreground">
                直接复用「模型服务」中已启用模型，零双边同步；新建知识库将自动继承以下默认模型。
              </p>
            </div>
            <Badge variant="secondary" className="text-xs font-normal">
              原生 Rust RAG · pgvector + Tantivy
            </Badge>
          </div>

          <FieldGroup className="form-grid">
            <Field>
              <FieldLabel>默认嵌入模型（Embedding）</FieldLabel>
              <Select
                value={form.embedding_model_id || NONE_VAL}
                onValueChange={(v) => setForm({ ...form, embedding_model_id: v === NONE_VAL ? '' : v })}
              >
                <SelectTrigger className="w-full">
                  <SelectValue placeholder="未绑定（仅使用中文 BM25 关键词检索）" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={NONE_VAL}>不绑定（纯 BM25 模式）</SelectItem>
                  {embeddingModels.map((m) => (
                    <SelectItem key={m.id} value={m.id}>
                      {m.name} ({m.model_id})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <FieldDescription>
                {embeddingModels.length === 0
                  ? '尚未添加嵌入模型；不绑定也可直接创建纯关键词（BM25）知识库。'
                  : '不同知识库可独立选用不同维度的嵌入模型。'}
              </FieldDescription>
            </Field>

            <Field>
              <FieldLabel>默认重排模型（Rerank）</FieldLabel>
              <Select
                value={form.rerank_model_id || NONE_VAL}
                onValueChange={(v) => setForm({ ...form, rerank_model_id: v === NONE_VAL ? '' : v })}
              >
                <SelectTrigger className="w-full">
                  <SelectValue placeholder="不启用 Rerank（使用 RRF 融合排序）" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={NONE_VAL}>不启用 Rerank</SelectItem>
                  {rerankModels.map((m) => (
                    <SelectItem key={m.id} value={m.id}>
                      {m.name} ({m.model_id})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>

            <Field>
              <FieldLabel>默认视觉理解模型（VLM）</FieldLabel>
              <Select
                value={form.vlm_model_id || NONE_VAL}
                onValueChange={(v) => setForm({ ...form, vlm_model_id: v === NONE_VAL ? '' : v })}
              >
                <SelectTrigger className="w-full">
                  <SelectValue placeholder="不绑定视觉模型" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={NONE_VAL}>不绑定</SelectItem>
                  {vlmModels.map((m) => (
                    <SelectItem key={m.id} value={m.id}>
                      {m.name} ({m.model_id})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <FieldDescription>仅列出已开启「支持视觉」的对话模型，用于图片与文档插图描述。</FieldDescription>
            </Field>

            <Field>
              <FieldLabel>默认摘要生成模型（Summary）</FieldLabel>
              <Select
                value={form.summary_model_id || NONE_VAL}
                onValueChange={(v) => setForm({ ...form, summary_model_id: v === NONE_VAL ? '' : v })}
              >
                <SelectTrigger className="w-full">
                  <SelectValue placeholder="不绑定摘要模型" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={NONE_VAL}>不绑定</SelectItem>
                  {chatModels.map((m) => (
                    <SelectItem key={m.id} value={m.id}>
                      {m.name} ({m.model_id})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
          </FieldGroup>
        </CardContent>
      </Card>

      <Card>
        <CardContent className="flex flex-col gap-5 pt-1">
          <div>
            <h3 className="text-sm font-semibold">默认切分与混合检索参数</h3>
            <p className="text-xs text-muted-foreground">
              支持自动 / 按标题切分 / 结构感知 / 按长度切分四种策略，叠加父子分块（Parent-Child）与 pgvector + Tantivy 双路并发召回。
            </p>
          </div>

          <ChunkStrategyFields
            value={{
              chunk_strategy: dc.chunk_strategy || 'auto',
              heading_max_level: dc.heading_max_level || 6,
              separators: dc.separators?.length ? dc.separators : [...DEFAULT_SEPARATORS],
              chunk_size: dc.chunk_size,
              chunk_overlap: dc.chunk_overlap,
              parent_child_enabled: dc.parent_child_enabled,
              parent_chunk_size: dc.parent_chunk_size,
            }}
            onChange={(patch) =>
              setForm({
                ...form,
                default_config: { ...dc, ...patch },
              })
            }
          />

          <FieldGroup className="form-grid">
            <Field>
              <FieldLabel>默认召回返回条数（Top-K）</FieldLabel>
              <Input
                type="number"
                min={1}
                max={50}
                value={dc.rerank_top_k}
                onChange={(e) =>
                  setForm({
                    ...form,
                    default_config: { ...dc, rerank_top_k: Number(e.target.value) || 8 },
                  })
                }
              />
            </Field>
            <Field>
              <FieldLabel>Rerank 相关性阈值（0 ~ 1）</FieldLabel>
              <Input
                type="number"
                step="0.05"
                min={0}
                max={1}
                value={dc.rerank_threshold}
                onChange={(e) =>
                  setForm({
                    ...form,
                    default_config: { ...dc, rerank_threshold: Number(e.target.value) || 0 },
                  })
                }
              />
            </Field>
            <Field>
              <FieldLabel>RRF 融合常数 k</FieldLabel>
              <Input
                type="number"
                min={1}
                max={200}
                value={dc.rrf_k}
                onChange={(e) =>
                  setForm({
                    ...form,
                    default_config: { ...dc, rrf_k: Number(e.target.value) || 60 },
                  })
                }
              />
            </Field>
          </FieldGroup>

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <SwitchField
              label="默认启用父子分块"
              checked={dc.parent_child_enabled}
              onChange={(v) =>
                setForm({ ...form, default_config: { ...dc, parent_child_enabled: v } })
              }
            />
            <SwitchField
              label="默认启用 VLM 插图理解"
              checked={dc.vlm_enabled}
              onChange={(v) =>
                setForm({ ...form, default_config: { ...dc, vlm_enabled: v } })
              }
            />
            <SwitchField
              label="默认生成文档摘要"
              checked={dc.summary_enabled}
              onChange={(v) =>
                setForm({ ...form, default_config: { ...dc, summary_enabled: v } })
              }
            />
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardContent className="flex flex-col gap-5 pt-1">
          <div>
            <h3 className="text-sm font-semibold">扫描 PDF 外部 OCR 解析服务（可选）</h3>
            <p className="text-xs text-muted-foreground">
              常规 Office / 电子版 PDF / CSV / EPUB 由内置 Rust anydoc 毫秒级直解析；仅当遇到纯图扫描 PDF（NeedsOcr）时才会调用此外部 HTTP 服务（兼容 MinerU / Docling / 自定义 multipart /parse）。
            </p>
          </div>

          <FieldGroup className="form-grid">
            <Field>
              <FieldLabel>外部 OCR 解析端点 URL</FieldLabel>
              <Input
                value={form.ocr_parser_url}
                onChange={(e) => setForm({ ...form, ocr_parser_url: e.target.value })}
                placeholder="例如：http://mineru.internal:8000/parse"
              />
            </Field>
            <Field>
              <FieldLabel>
                访问令牌（Bearer Token，只写不读）
                {form.has_ocr_parser_token && !clearOcrToken && (
                  <Badge variant="secondary" className="ml-2 text-[10px] font-normal">
                    已加密保存
                  </Badge>
                )}
              </FieldLabel>
              <div className="flex items-center gap-2">
                <Input
                  type="password"
                  value={ocrTokenInput}
                  onChange={(e) => {
                    setOcrTokenInput(e.target.value)
                    setClearOcrToken(false)
                  }}
                  placeholder={form.has_ocr_parser_token ? '留空保留原加密令牌' : '可选'}
                />
                {form.has_ocr_parser_token && (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => {
                      setClearOcrToken((v) => !v)
                      setOcrTokenInput('')
                    }}
                  >
                    {clearOcrToken ? '撤销清空' : '清空'}
                  </Button>
                )}
              </div>
            </Field>
          </FieldGroup>

          <div className="flex flex-wrap items-center justify-between gap-3">
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={testingOcr || !form.ocr_parser_url.trim()}
              onClick={() => void handleTestOcr()}
            >
              {testingOcr ? <LoaderCircle className="size-3.5 animate-spin" /> : <Zap className="size-3.5" />}
              测试 OCR 连通性
            </Button>

            <Button type="submit" disabled={saving}>
              {saving ? <LoaderCircle className="size-4 animate-spin" /> : <Save className="size-4" />}
              保存知识库配置
            </Button>
          </div>
        </CardContent>
      </Card>
    </form>
  )
}
