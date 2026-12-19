import { useId, type ReactNode } from 'react'
import {
  CircleCheck,
  CircleDashed,
  CircleX,
  Copy,
  LoaderCircle,
  Pencil,
  Plus,
  Trash2,
  Zap,
} from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardFooter, CardHeader, CardTitle } from '@/components/ui/card'
import { Field, FieldContent, FieldDescription, FieldLabel } from '@/components/ui/field'
import { Switch } from '@/components/ui/switch'
import { cn } from '@/lib/utils'
import type { AiModelRecord } from '@/features/ai/types'
import { formatThinkingShort, normalizeThinkingLevels } from '@/features/ai/thinking'
import {
  MODEL_TYPE_LABELS,
  STRATEGY_LABELS,
  displayUrl,
  formatLatency,
  formatTokens,
  modelTypeOf,
  providerMark,
  type EndpointStrategy,
  type ProbeResult,
} from './model-config'

export function ProviderLogo({ label, small = false }: { label: string; small?: boolean }) {
  return (
    <span className={cn('ai-provider-mark', small && 'ai-provider-mark-sm')} aria-hidden="true">
      {providerMark(label)}
    </span>
  )
}

export function EditorSection({
  index,
  title,
  children,
}: {
  index?: string
  title: string
  children: ReactNode
}) {
  return (
    <section className="flex scroll-mt-4 flex-col gap-4">
      <h3 className="flex items-baseline gap-2 text-sm font-medium">
        {index && <span className="font-mono text-xs text-muted-foreground">{index}</span>}
        {title}
      </h3>
      {children}
    </section>
  )
}

export function SwitchField({
  label,
  checked,
  onChange,
  disabled,
  hint,
}: {
  label: string
  checked: boolean
  onChange: (next: boolean) => void
  disabled?: boolean
  hint?: string
}) {
  const id = useId()
  return (
    <Field orientation="horizontal" data-disabled={disabled || undefined}>
      <FieldContent>
        <FieldLabel htmlFor={id}>{label}</FieldLabel>
        {hint && <FieldDescription>{hint}</FieldDescription>}
      </FieldContent>
      <Switch id={id} checked={checked} onCheckedChange={onChange} disabled={disabled} />
    </Field>
  )
}

export function ModelCard({
  row,
  providerName,
  probe,
  probing,
  onProbe,
  onEdit,
  onCopy,
  onDelete,
}: {
  row: AiModelRecord
  providerName: string
  probe?: ProbeResult
  probing: boolean
  onProbe: (row: AiModelRecord) => void
  onEdit: (row: AiModelRecord) => void
  onCopy: (row: AiModelRecord) => void
  onDelete: (row: AiModelRecord) => void
}) {
  const type = modelTypeOf(row)
  const endpointCount = 1 + (row.endpoints?.length || 0)
  const strategy: EndpointStrategy = row.endpoint_strategy === 'balanced' ? 'balanced' : 'failover'
  const showBadges =
    type !== 'chat' ||
    row.is_default ||
    row.supports_images ||
    row.supports_reasoning ||
    row.thinking_prefill

  return (
    <Card role="group" aria-label={row.name}>
      <CardHeader>
        <div className="flex items-center gap-3">
          <ProviderLogo label={providerName} />
          <div className="min-w-0 flex-1">
            <CardTitle className="truncate" title={row.name}>
              {row.name}
            </CardTitle>
            <CardDescription className="truncate font-mono text-xs" title={row.model_id}>
              {row.model_id} · {row.wire_api === 'responses' ? 'responses' : 'chat'}
            </CardDescription>
          </div>
          <Badge variant={row.is_enabled ? 'secondary' : 'outline'}>{row.is_enabled ? '启用' : '停用'}</Badge>
        </div>
      </CardHeader>

      <CardContent className="flex flex-col gap-3">
        <p className="truncate font-mono text-xs text-muted-foreground" title={row.base_url}>
          {displayUrl(row.base_url)}
        </p>

        {showBadges && (
          <div className="flex flex-wrap gap-1.5">
            {type !== 'chat' && <Badge variant="secondary">{MODEL_TYPE_LABELS[type]}模型</Badge>}
            {row.is_default && <Badge>对话默认</Badge>}
            {row.supports_reasoning && (
              <Badge variant="outline" title={`支持思考强度：${normalizeThinkingLevels(row.thinking_levels, true).join(', ')}`}>
                思考 · {formatThinkingShort(row.default_thinking_level)}
              </Badge>
            )}
            {row.supports_images && <Badge variant="outline">视觉</Badge>}
            {row.thinking_prefill && <Badge variant="outline">Prefill</Badge>}
          </div>
        )}

        <div className="flex flex-col gap-1 rounded-md bg-muted/50 px-3 py-2 text-xs">
          <span className="font-medium">
            端点 {endpointCount}
            {endpointCount > 1 && ` · ${STRATEGY_LABELS[strategy]}`}
            {row.has_api_key ? ' · 密钥已加密' : ' · 无密钥'}
          </span>
          <span className="text-muted-foreground">
            {providerName}
            {row.max_concurrency > 0 ? ` · 并发上限 ${row.max_concurrency}` : ' · 不限并发'}
          </span>
        </div>

        <p className="text-xs text-muted-foreground">
          上下文 {formatTokens(row.context_window)} · 输出 {formatTokens(row.max_tokens)}
          {row.input_price_per_1m > 0 || row.output_price_per_1m > 0
            ? ` · $${row.input_price_per_1m}/$${row.output_price_per_1m}`
            : ''}
        </p>

        {probing ? (
          <p className="flex items-center gap-2 text-sm text-muted-foreground">
            <LoaderCircle className="size-4 animate-spin" />
            正在测试连接…
          </p>
        ) : probe ? (
          <p
            className={cn(
              'flex items-center gap-2 text-sm',
              probe.ok ? 'text-success' : 'text-destructive',
            )}
          >
            {probe.ok ? <CircleCheck className="size-4 shrink-0" /> : <CircleX className="size-4 shrink-0" />}
            <span className="min-w-0 flex-1 truncate" title={probe.message}>
              {probe.ok ? `连接正常 · ${formatLatency(probe.latency_ms)}` : probe.message}
            </span>
          </p>
        ) : (
          <p className="flex items-center gap-2 text-sm text-muted-foreground">
            <CircleDashed className="size-4 shrink-0" />
            尚未测试连接
          </p>
        )}
      </CardContent>

      <CardFooter className="flex-wrap gap-2">
        <Button
          variant="outline"
          size="sm"
          disabled={probing}
          onClick={() => onProbe(row)}
        >
          {probing ? (
            <LoaderCircle className="animate-spin" data-icon="inline-start" />
          ) : (
            <Zap data-icon="inline-start" />
          )}
          测试连接
        </Button>
        <Button variant="outline" size="sm" onClick={() => onCopy(row)}>
          <Copy data-icon="inline-start" />
          复制
        </Button>
        <Button variant="outline" size="sm" onClick={() => onEdit(row)}>
          <Pencil data-icon="inline-start" />
          编辑
        </Button>
        <Button
          variant="ghost"
          size="sm"
          className="ms-auto text-muted-foreground hover:text-destructive"
          onClick={() => onDelete(row)}
        >
          <Trash2 data-icon="inline-start" />
          删除
        </Button>
      </CardFooter>
    </Card>
  )
}

export function AddModelCard({ onClick }: { onClick: () => void }) {
  return (
    <button type="button" className="ai-add-card" onClick={onClick}>
      <Plus className="size-5" aria-hidden="true" />
      <span className="font-medium">新增模型</span>
      <span className="text-sm text-muted-foreground">从服务商预设开始</span>
    </button>
  )
}
