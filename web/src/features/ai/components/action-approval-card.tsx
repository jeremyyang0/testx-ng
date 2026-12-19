import { useEffect, useId, useMemo, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  ChevronDown,
  ClipboardList,
  Clock,
  Layers,
  LoaderCircle,
  RefreshCw,
  ShieldAlert,
  X,
  XCircle,
} from 'lucide-react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Label } from '@/components/ui/label'
import { cn } from '@/lib/utils'
import { aiApi } from '../api'
import type { ActionCardPayload, CompositeActionResult, FormFieldSpec } from '../types'
import { BatchActionView, FormFieldWidget } from './batch-action-view'

const SINGLE_CARD_HEIGHT = 440
const COMPOSITE_CARD_HEIGHT = 560

const STATUS_META: Record<string, { label: string; variant: 'outline' | 'secondary' | 'destructive' }> = {
  pending: { label: '待提交', variant: 'outline' },
  executing: { label: '执行中', variant: 'secondary' },
  confirmed: { label: '已提交', variant: 'secondary' },
  cancelled: { label: '已取消', variant: 'secondary' },
  expired: { label: '已过期', variant: 'secondary' },
  partial: { label: '部分失败', variant: 'outline' },
  failed: { label: '执行失败', variant: 'destructive' },
}

function DiffBlock({ diff }: { diff: string }) {
  return (
    <pre className="max-h-52 overflow-auto rounded-md border bg-muted/50 p-2.5 font-mono text-[11px] leading-relaxed">
      {diff.split('\n').map((line, i) => {
        const cls = line.startsWith('+')
          ? 'text-emerald-600 dark:text-emerald-400'
          : line.startsWith('-')
            ? 'text-rose-600 dark:text-rose-400'
            : line.startsWith('@@')
              ? 'text-sky-600 dark:text-sky-400'
              : 'text-muted-foreground'
        return (
          <div key={i} className={cls}>
            {line}
          </div>
        )
      })}
    </pre>
  )
}

export function ActionApprovalCard({
  sessionId,
  initial,
  onUpdated,
  onRetryCreated,
}: {
  sessionId: string
  initial: ActionCardPayload
  onUpdated?: (next: ActionCardPayload) => void
  onRetryCreated?: (retryCard: ActionCardPayload) => void
}) {
  const navigate = useNavigate()
  const idPrefix = useId()
  const [card, setCard] = useState<ActionCardPayload>(initial)
  useEffect(() => {
    setCard((prev) => ({
      ...prev,
      ...initial,
      spec: initial.spec ?? prev.spec,
      previews: initial.previews ?? prev.previews,
    }))
  }, [initial.audit.id, initial.audit.status, initial.auto_executed, initial.spec])

  const [values, setValues] = useState<Record<string, unknown>>(() => ({
    ...(initial.spec?.values || (initial.audit.request_data?.values as Record<string, unknown>) || {}),
  }))
  const [selected, setSelected] = useState<number[]>(() => (initial.previews || []).map((p) => p.index))
  const [busy, setBusy] = useState(false)
  const [retrying, setRetrying] = useState(false)
  const [hydrating, setHydrating] = useState(false)
  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>(initial.errors || {})

  const { audit, spec, previews } = card
  const isComposite =
    audit.kind === 'batch' ||
    audit.kind === 'composite' ||
    spec?.mode === 'batch' ||
    spec?.mode === 'plan' ||
    Boolean(spec?.batch) ||
    Boolean(spec?.plan)
  const isPending = audit.status === 'pending'
  const canRetryFailed = audit.status === 'partial' || audit.status === 'failed'
  const [expanded, setExpanded] = useState(isPending || audit.status === 'partial')
  const open = isPending || expanded

  // 刷新页面或展开历史卡片时，若当前卡片尚未带有完整 FormSpec，则按需从后端拉取水合
  useEffect(() => {
    const needsSpec = open && !spec && Boolean(audit.id) && Boolean(sessionId)
    if (!needsSpec || hydrating) return
    let cancelled = false
    setHydrating(true)
    aiApi
      .getAction(sessionId, audit.id)
      .then((fresh) => {
        if (cancelled) return
        setCard((prev) => ({ ...prev, ...fresh, auto_executed: prev.auto_executed }))
        if (fresh.spec?.values && fresh.audit.kind === 'single') {
          setValues(fresh.spec.values)
        }
        if (fresh.errors) setFieldErrors(fresh.errors)
      })
      .catch(() => {
        // 历史命令权限撤销或网络瞬断时保留摘要
      })
      .finally(() => {
        if (!cancelled) setHydrating(false)
      })
    return () => {
      cancelled = true
    }
  }, [open, spec, audit.id, sessionId])

  const compositeResult = useMemo<CompositeActionResult | null>(() => {
    const rd = audit.result_data
    if (!rd || typeof rd !== 'object') return null
    if (Array.isArray(rd.items) || typeof rd.kind === 'string') {
      return rd as unknown as CompositeActionResult
    }
    return null
  }, [audit.result_data])

  const diffPreview = typeof spec?.refs?.diff_preview === 'string' ? spec.refs.diff_preview : ''
  const meta = STATUS_META[audit.status] ?? { label: audit.status, variant: 'secondary' as const }
  const StatusIcon = isPending ? Clock : audit.status === 'confirmed' ? CheckCircle2 : XCircle

  const handleFieldChange = (key: string, val: unknown) => {
    setValues((prev) => ({ ...prev, [key]: val }))
    setFieldErrors((prev) => {
      if (!prev[key]) return prev
      const copy = { ...prev }
      delete copy[key]
      return copy
    })
  }

  const refreshSpec = async () => {
    if (audit.kind !== 'single' || !isPending) return
    try {
      const next = await aiApi.resolveAction(sessionId, audit.id, values)
      setCard((prev) => ({ ...prev, ...next }))
      if (next.spec?.values) setValues(next.spec.values)
      setFieldErrors(next.errors || {})
    } catch {
      // ignore transient resolve error
    }
  }

  const doConfirmSingleOrFallback = async (retryFailedOnly = false) => {
    setBusy(true)
    setFieldErrors({})
    try {
      const body =
        audit.kind === 'single'
          ? { values }
          : { selected_indices: selected, retry_failed_only: retryFailedOnly }
      const res = await aiApi.confirmAction(sessionId, audit.id, body)
      const nextCard: ActionCardPayload = { ...card, audit: res.audit }
      setCard(nextCard)
      setExpanded(res.audit.status === 'partial' || res.audit.status === 'failed')
      onUpdated?.(nextCard)
      if (res.ok) toast.success(res.message || '操作已确认执行')
      else toast.warning(res.message || '部分项执行失败，可重新生成失败项草稿')
    } catch (e) {
      const err = e as Error & { fieldErrors?: Record<string, string> }
      if (err.fieldErrors) setFieldErrors(err.fieldErrors)
      toast.error(err.message)
    } finally {
      setBusy(false)
    }
  }

  const doConfirmComposite = async (payload: Record<string, unknown>) => {
    setBusy(true)
    setFieldErrors({})
    try {
      const res = await aiApi.confirmAction(sessionId, audit.id, { values: payload })
      // 提交后重新拉取一次水合后的只读表单以精准展示提交态
      let hydratedSpec = card.spec
      try {
        const fresh = await aiApi.getAction(sessionId, audit.id)
        if (fresh.spec) hydratedSpec = fresh.spec
      } catch {
        // 忽略水合失败，继续使用当前 spec
      }
      const nextCard: ActionCardPayload = { ...card, audit: res.audit, spec: hydratedSpec }
      setCard(nextCard)
      setExpanded(res.audit.status === 'partial' || res.audit.status === 'failed')
      onUpdated?.(nextCard)
      if (res.ok) toast.success(res.message || '批量/组合操作已全部执行完成')
      else toast.warning(res.message || '部分项执行失败，可仅针对失败项重新生成草稿')
    } catch (e) {
      const err = e as Error & { fieldErrors?: Record<string, string> }
      if (err.fieldErrors) setFieldErrors(err.fieldErrors)
      toast.error(err.message)
    } finally {
      setBusy(false)
    }
  }

  const doCancel = async () => {
    setBusy(true)
    try {
      const updated = await aiApi.cancelAction(sessionId, audit.id)
      const nextCard: ActionCardPayload = { ...card, audit: updated }
      setCard(nextCard)
      setExpanded(false)
      onUpdated?.(nextCard)
      toast.info('已取消操作')
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setBusy(false)
    }
  }

  const doRetryFailedDraft = async () => {
    setRetrying(true)
    try {
      const retryCard = await aiApi.retryFailedAction(sessionId, audit.id)
      onRetryCreated?.(retryCard)
      toast.success('已仅针对失败项生成新的待审批草稿')
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setRetrying(false)
    }
  }

  const renderField = (f: FormFieldSpec) => {
    const val = values[f.key]
    const err = fieldErrors[f.key]
    const disabled = !isPending || Boolean(f.readonly)
    const fieldId = `${idPrefix}-${f.key}`

    return (
      <div key={f.key} className="space-y-1">
        <Label htmlFor={fieldId} className="text-xs">
          {f.label}
          {f.required && <span className="ml-0.5 text-destructive">*</span>}
        </Label>
        <FormFieldWidget
          field={f}
          id={fieldId}
          value={val}
          invalid={Boolean(err)}
          disabled={disabled}
          onChange={(next) => handleFieldChange(f.key, next)}
          onBlur={() => void refreshSpec()}
        />
        {err && <div className="text-[11px] text-destructive">{err}</div>}
      </div>
    )
  }

  const summaryMsg =
    typeof audit.result_data?.message === 'string'
      ? audit.result_data.message
      : audit.error_message || null

  const headerSubtitle = useMemo(() => {
    if (!open && summaryMsg) return summaryMsg
    if (!open && spec?.items && spec.items.length > 0) {
      return spec.items
        .slice(0, 3)
        .map((it) => `${it.label}：${it.value == null ? '-' : String(it.value)}`)
        .join(' · ')
    }
    if (open) {
      if (spec?.mode === 'batch' && spec.batch) {
        return `同构批量 · ${spec.batch.command_id}（${spec.batch.batch_mode === 'per_item' ? '逐项编辑' : '统一修改'}）`
      }
      if (spec?.mode === 'plan' && spec.plan) {
        return `异构组合计划 · ${spec.plan.steps.length} 步`
      }
      if (audit.command_id) return audit.command_id
    }
    return null
  }, [open, summaryMsg, spec, audit.command_id])

  const useRichBatchView = Boolean(
    isComposite && spec && (spec.batch || spec.plan || spec.mode === 'batch' || spec.mode === 'plan'),
  )

  return (
    <section
      data-testid="action-card"
      aria-label={audit.title || audit.command_id}
      className={cn(
        'flex w-full min-w-0 flex-col overflow-hidden rounded-xl border bg-card text-card-foreground',
        audit.danger && isPending && 'border-destructive/40',
      )}
      style={open ? { maxHeight: isComposite ? COMPOSITE_CARD_HEIGHT : SINGLE_CARD_HEIGHT } : undefined}
    >
      <header className={cn('flex shrink-0 items-center gap-2.5 px-3 py-2.5', open && 'border-b')}>
        <div
          className={cn(
            'flex size-7 shrink-0 items-center justify-center rounded-md',
            audit.danger ? 'bg-destructive/10 text-destructive' : 'bg-muted text-muted-foreground',
          )}
        >
          {audit.danger ? (
            <ShieldAlert className="size-4" />
          ) : isComposite ? (
            <Layers className="size-4" />
          ) : (
            <ClipboardList className="size-4" />
          )}
        </div>
        <div className="min-w-0 flex-1">
          <div className="truncate text-sm font-medium" title={audit.title || audit.command_id}>
            {audit.title || audit.command_id}
          </div>
          {headerSubtitle && (
            <div
              className={cn(
                'truncate text-xs',
                open ? 'font-mono text-[11px] text-muted-foreground' : audit.status === 'failed' ? 'text-destructive' : 'text-muted-foreground',
              )}
              title={headerSubtitle}
            >
              {headerSubtitle}
            </div>
          )}
        </div>
        <Badge variant={meta.variant} className="shrink-0 gap-1">
          <StatusIcon className={cn('size-3', audit.status === 'confirmed' && 'text-emerald-600 dark:text-emerald-400')} />
          {card.auto_executed && audit.status === 'confirmed'
            ? 'Bypass 自动执行'
            : audit.danger && isPending
              ? '高危待确认'
              : meta.label}
        </Badge>
        {!isPending && (
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-expanded={expanded}
            aria-label={expanded ? '收起提交内容' : '查看提交内容'}
            onClick={() => setExpanded((v) => !v)}
          >
            <ChevronDown className={cn('transition-transform', expanded && 'rotate-180')} />
          </Button>
        )}
      </header>

      {open &&
        (useRichBatchView && spec ? (
          <BatchActionView
            spec={spec}
            readOnly={!isPending}
            submitting={busy}
            retrying={retrying}
            serverErrors={fieldErrors}
            result={compositeResult}
            onSubmit={doConfirmComposite}
            onCancel={() => void doCancel()}
            onRetryFailed={canRetryFailed ? doRetryFailedDraft : undefined}
            onOpenTask={(path) => navigate(path)}
          />
        ) : (
          <>
            <div className="min-h-0 flex-1 space-y-3 overflow-y-auto px-3.5 py-3">
              {hydrating && (
                <div className="flex items-center gap-2 py-4 text-xs text-muted-foreground">
                  <LoaderCircle className="size-3.5 animate-spin" />
                  <span>正在加载审批详情…</span>
                </div>
              )}

              {spec?.notices && spec.notices.length > 0 && (
                <div className="space-y-1.5">
                  {spec.notices.map((n, i) => (
                    <div
                      key={i}
                      className="flex items-start gap-1.5 rounded-md border border-amber-500/40 bg-amber-500/10 px-2.5 py-1.5 text-xs text-amber-700 dark:text-amber-300"
                    >
                      <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
                      <span>{n}</span>
                    </div>
                  ))}
                </div>
              )}

              {spec?.items && spec.items.length > 0 && (
                <div className="flex flex-wrap gap-x-4 gap-y-1 rounded-md bg-muted/50 px-3 py-2 text-xs">
                  {spec.items.map((it, i) => (
                    <div key={i}>
                      <span className="text-muted-foreground">{it.label}：</span>
                      <span className="font-medium">{String(it.value ?? '')}</span>
                    </div>
                  ))}
                </div>
              )}

              {diffPreview && (
                <div className="space-y-1">
                  <div className="text-xs font-medium text-muted-foreground">变更差异预览 (Diff)</div>
                  <DiffBlock diff={diffPreview} />
                </div>
              )}

              {audit.kind === 'single' && spec?.fields && spec.fields.length > 0 && (
                <div className="grid gap-3 sm:grid-cols-2">
                  {spec.fields.map((f) => (
                    <div key={f.key} className={f.widget === 'textarea' ? 'sm:col-span-2' : undefined}>
                      {renderField(f)}
                    </div>
                  ))}
                </div>
              )}

              {!useRichBatchView &&
                (audit.kind === 'batch' || audit.kind === 'composite') &&
                previews &&
                previews.length > 0 && (
                  <div className="space-y-1.5">
                    {previews.map((item) => {
                      const checked = selected.includes(item.index)
                      return (
                        <div
                          key={item.index}
                          className="flex items-start gap-2 rounded-md border bg-background/70 px-2.5 py-2 text-xs"
                        >
                          <Checkbox
                            checked={checked}
                            disabled={!isPending}
                            onCheckedChange={(v) =>
                              setSelected((prev) =>
                                v ? [...prev, item.index] : prev.filter((x) => x !== item.index),
                              )
                            }
                          />
                          <div className="min-w-0 flex-1">
                            <div className="flex items-center gap-1.5 font-medium">
                              <span className="font-mono text-muted-foreground">#{item.index + 1}</span>
                              <span>{item.label}</span>
                              {item.danger && (
                                <Badge variant="destructive" className="h-4 px-1 text-[10px]">
                                  高危
                                </Badge>
                              )}
                            </div>
                            <div className="mt-0.5 truncate font-mono text-[11px] text-muted-foreground">
                              {JSON.stringify(item.values)}
                            </div>
                          </div>
                        </div>
                      )
                    })}
                  </div>
                )}

              {summaryMsg && (
                <div className="rounded-md bg-muted/60 px-3 py-2 text-xs">{summaryMsg}</div>
              )}
            </div>

            {(isPending || canRetryFailed) && (
              <footer className="flex shrink-0 items-center justify-end gap-2 border-t bg-muted/30 px-3.5 py-2">
                {isPending && (
                  <>
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      disabled={busy}
                      onClick={() => void doCancel()}
                    >
                      <X data-icon="inline-start" />
                      取消
                    </Button>
                    <Button
                      type="button"
                      size="sm"
                      variant={audit.danger ? 'destructive' : 'default'}
                      disabled={busy}
                      onClick={() => void doConfirmSingleOrFallback(false)}
                    >
                      <Check data-icon="inline-start" />
                      {spec?.submit_label || '确认执行'}
                    </Button>
                  </>
                )}
                {canRetryFailed && (
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={busy || retrying}
                    onClick={() =>
                      void (isComposite ? doRetryFailedDraft() : doConfirmSingleOrFallback(true))
                    }
                  >
                    <RefreshCw data-icon="inline-start" />
                    {isComposite ? '仅对失败项重新生成草稿' : '仅重试失败项'}
                  </Button>
                )}
              </footer>
            )}
          </>
        ))}
    </section>
  )
}
