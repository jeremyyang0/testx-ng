import { useEffect, useId, useMemo, useState } from 'react'
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ExternalLink,
  LoaderCircle,
  RotateCcw,
  SlidersHorizontal,
  X,
  XCircle,
} from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { RadioGroup, RadioGroupItem } from '@/components/ui/radio-group'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { Textarea } from '@/components/ui/textarea'
import { cn } from '@/lib/utils'
import type {
  BatchDiff,
  BatchItemSpec,
  BatchResultItem,
  CompositeActionResult,
  FormFieldSpec,
  FormSpec,
  PlanStepSpec,
} from '../types'

const CLEAR_SENTINEL = '__testx_clear__'

function formatFieldDisplay(field: FormFieldSpec | undefined, value: unknown): string {
  if (
    value === undefined ||
    value === null ||
    (typeof value === 'string' && !value.trim()) ||
    (Array.isArray(value) && value.length === 0)
  ) {
    return '（空）'
  }
  if (field?.widget === 'switch') return value ? '是' : '否'
  const labels = new Map((field?.options ?? []).map((opt) => [String(opt.value), opt.label]))
  if (Array.isArray(value)) return value.map((item) => labels.get(String(item)) ?? String(item)).join('、')
  return labels.get(String(value)) ?? String(value)
}

function MultiSelectField({
  id,
  options,
  value,
  disabled,
  invalid,
  onChange,
}: {
  id: string
  options: Array<{ value: unknown; label: string }>
  value: unknown[]
  disabled: boolean
  invalid?: boolean
  onChange: (next: unknown[]) => void
}) {
  const selectedKeys = useMemo(() => new Set(value.map((v) => String(v))), [value])
  const labelMap = useMemo(() => new Map(options.map((o) => [String(o.value), o.label])), [options])

  const toggle = (optVal: unknown) => {
    const key = String(optVal)
    if (selectedKeys.has(key)) {
      onChange(value.filter((v) => String(v) !== key))
    } else {
      onChange([...value, optVal])
    }
  }

  return (
    <Popover>
      <PopoverTrigger asChild>
        <button
          id={id}
          type="button"
          disabled={disabled}
          aria-invalid={invalid}
          className={cn(
            'flex min-h-8 w-full flex-wrap items-center justify-between gap-1 rounded-md border bg-background px-2 py-1 text-left text-xs transition-colors hover:bg-muted/40 disabled:cursor-not-allowed disabled:opacity-50',
            invalid && 'border-destructive',
          )}
        >
          <span className="flex min-w-0 flex-1 flex-wrap items-center gap-1">
            {value.length === 0 ? (
              <span className="text-muted-foreground">请选择</span>
            ) : (
              value.map((v) => {
                const key = String(v)
                return (
                  <Badge key={key} variant="secondary" className="h-5 gap-1 px-1.5 text-[11px] font-normal">
                    <span className="max-w-28 truncate">{labelMap.get(key) ?? key}</span>
                    {!disabled && (
                      <span
                        role="button"
                        tabIndex={-1}
                        className="cursor-pointer opacity-70 hover:opacity-100"
                        onClick={(e) => {
                          e.stopPropagation()
                          toggle(v)
                        }}
                      >
                        <X className="size-2.5" />
                      </span>
                    )}
                  </Badge>
                )
              })
            )}
          </span>
          <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" />
        </button>
      </PopoverTrigger>
      <PopoverContent align="start" className="w-60 p-1.5">
        {options.length === 0 ? (
          <div className="px-2 py-1.5 text-xs text-muted-foreground">暂无可选项</div>
        ) : (
          <div className="max-h-52 space-y-0.5 overflow-y-auto">
            {options.map((opt) => {
              const key = String(opt.value)
              const checked = selectedKeys.has(key)
              return (
                <label
                  key={key}
                  className="flex cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-xs hover:bg-muted"
                >
                  <Checkbox checked={checked} onCheckedChange={() => toggle(opt.value)} />
                  <span className="truncate">{opt.label}</span>
                </label>
              )
            })}
          </div>
        )}
      </PopoverContent>
    </Popover>
  )
}

export function FormFieldWidget({
  field,
  value,
  onChange,
  onBlur,
  disabled,
  invalid,
  id,
}: {
  field: FormFieldSpec
  value: unknown
  onChange: (value: unknown) => void
  onBlur?: () => void
  disabled: boolean
  invalid?: boolean
  id: string
}) {
  const locked = disabled || Boolean(field.readonly)
  const options = field.options ?? []

  switch (field.widget) {
    case 'textarea':
      return (
        <Textarea
          id={id}
          rows={2}
          value={value === undefined || value === null ? '' : String(value)}
          disabled={locked}
          aria-invalid={invalid}
          className="text-xs"
          onChange={(event) => onChange(event.target.value)}
          onBlur={onBlur}
        />
      )
    case 'number':
      return (
        <Input
          id={id}
          type="number"
          step={field.rules?.integer ? 1 : 'any'}
          min={field.rules?.min}
          max={field.rules?.max}
          value={value === undefined || value === null ? '' : String(value)}
          disabled={locked}
          aria-invalid={invalid}
          className="h-8 text-xs"
          onChange={(event) => onChange(event.target.value === '' ? null : Number(event.target.value))}
          onBlur={onBlur}
        />
      )
    case 'switch':
      return (
        <div className="flex h-8 items-center">
          <Switch
            id={id}
            checked={Boolean(value)}
            disabled={locked}
            aria-invalid={invalid}
            onCheckedChange={onChange}
          />
        </div>
      )
    case 'radio':
      return (
        <RadioGroup
          value={value === undefined || value === null ? '' : String(value)}
          disabled={locked}
          aria-invalid={invalid}
          className="flex flex-wrap gap-2 pt-1"
          onValueChange={(next) =>
            onChange(options.find((option) => String(option.value) === next)?.value ?? next)
          }
        >
          {options.map((option) => {
            const optionId = `${id}-${String(option.value)}`
            return (
              <div key={String(option.value)} className="flex items-center gap-1.5">
                <RadioGroupItem id={optionId} value={String(option.value)} />
                <Label htmlFor={optionId} className="text-xs font-normal">
                  {option.label}
                </Label>
              </div>
            )
          })}
        </RadioGroup>
      )
    case 'select': {
      const strVal = value === undefined || value === null ? '' : String(value)
      return (
        <Select
          value={strVal || undefined}
          disabled={locked}
          onValueChange={(next) => {
            if (next === CLEAR_SENTINEL) {
              onChange(null)
              return
            }
            const matched = options.find((opt) => String(opt.value) === next)
            onChange(matched ? matched.value : next)
          }}
        >
          <SelectTrigger id={id} aria-invalid={invalid} className="h-8 w-full text-xs">
            <SelectValue placeholder="请选择" />
          </SelectTrigger>
          <SelectContent>
            {!field.required && strVal && (
              <SelectItem value={CLEAR_SENTINEL} className="text-xs text-muted-foreground">
                （清空）
              </SelectItem>
            )}
            {options.map((opt, idx) => (
              <SelectItem key={`${String(opt.value)}-${idx}`} value={String(opt.value)} className="text-xs">
                {opt.label}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      )
    }
    case 'multiselect':
      return (
        <MultiSelectField
          id={id}
          options={options}
          value={Array.isArray(value) ? value : []}
          disabled={locked}
          invalid={invalid}
          onChange={onChange}
        />
      )
    default:
      return (
        <Input
          id={id}
          value={value === undefined || value === null ? '' : String(value)}
          disabled={locked}
          aria-invalid={invalid}
          className="h-8 text-xs"
          onChange={(event) => onChange(event.target.value)}
          onBlur={onBlur}
        />
      )
  }
}

function ResultBadge({ item, precheckError }: { item?: BatchResultItem; precheckError?: string | null }) {
  if (precheckError) {
    return (
      <Badge variant="destructive" className="h-5 px-1.5 text-[10px]">
        预检未通过
      </Badge>
    )
  }
  if (!item) return null
  if (item.status === 'success') {
    return (
      <Badge variant="secondary" className="h-5 gap-1 px-1.5 text-[10px] text-emerald-700 dark:text-emerald-400">
        <CheckCircle2 className="size-3" />
        成功
      </Badge>
    )
  }
  if (item.status === 'failed') {
    return (
      <Badge variant="destructive" className="h-5 gap-1 px-1.5 text-[10px]">
        <XCircle className="size-3" />
        失败
      </Badge>
    )
  }
  return (
    <Badge variant="outline" className="h-5 px-1.5 text-[10px] text-muted-foreground">
      已跳过
    </Badge>
  )
}

/**
 * 单卡片批量/组合操作表单视图（复刻老版 TestX BatchActionView）：
 * - batch/uniform：顶部统一修改表单（支持追加/移除修改字段）+ 目标对象勾选清单 + 实时 Diff 与单行微调。
 * - batch/per_item：逐行独立对比编辑清单，每项显示原值参考。
 * - plan：异构跨命令组合步骤清单，每步显示所属命令、高风险标记与可编辑字段（支持展开全部字段）。
 */
export function BatchActionView({
  spec,
  readOnly = false,
  submitting = false,
  retrying = false,
  serverErrors = {},
  result = null,
  onSubmit,
  onCancel,
  onRetryFailed,
  onOpenTask,
}: {
  spec: FormSpec
  readOnly?: boolean
  submitting?: boolean
  retrying?: boolean
  serverErrors?: Record<string, string>
  result?: CompositeActionResult | null
  onSubmit: (values: Record<string, unknown>) => Promise<void>
  onCancel: () => void
  onRetryFailed?: () => Promise<void>
  onOpenTask?: (path: string) => void
}) {
  const idPrefix = useId()
  const isPlan = spec.mode === 'plan' || Boolean(spec.plan)
  const batch = spec.batch
  const plan = spec.plan

  const [commonValues, setCommonValues] = useState<Record<string, unknown>>(() => ({
    ...(batch?.common_values ?? {}),
  }))
  const [activePatchKeys, setActivePatchKeys] = useState<string[]>(() => [...(batch?.active_patch_keys ?? [])])
  const [selectedMap, setSelectedMap] = useState<Record<string, boolean>>(() => {
    const map: Record<string, boolean> = {}
    for (const item of batch?.items ?? []) map[item.item_id] = item.selected && !item.precheck_error
    for (const step of plan?.steps ?? []) map[step.step_id] = step.selected && !step.precheck_error
    return map
  })
  const [itemOverrides, setItemOverrides] = useState<Record<string, Record<string, unknown>>>(() => {
    const map: Record<string, Record<string, unknown>> = {}
    for (const item of batch?.items ?? []) {
      map[item.item_id] =
        batch?.batch_mode === 'per_item'
          ? Object.fromEntries((batch.editable_keys ?? []).map((key) => [key, item.values[key]]))
          : { ...(item.overrides ?? {}) }
    }
    return map
  })
  const [stepValues, setStepValues] = useState<Record<string, Record<string, unknown>>>(() => {
    const map: Record<string, Record<string, unknown>> = {}
    for (const step of plan?.steps ?? []) map[step.step_id] = { ...(step.values ?? {}) }
    return map
  })
  const [expandedRowId, setExpandedRowId] = useState<string | null>(null)
  const [expandedStepAllFields, setExpandedStepAllFields] = useState<Record<string, boolean>>({})
  const [filterMode, setFilterMode] = useState<'all' | 'error'>('all')

  useEffect(() => {
    setCommonValues({ ...(spec.batch?.common_values ?? {}) })
    setActivePatchKeys([...(spec.batch?.active_patch_keys ?? [])])
    const nextSel: Record<string, boolean> = {}
    const nextOverrides: Record<string, Record<string, unknown>> = {}
    for (const item of spec.batch?.items ?? []) {
      nextSel[item.item_id] = item.selected && !item.precheck_error
      nextOverrides[item.item_id] =
        spec.batch?.batch_mode === 'per_item'
          ? Object.fromEntries((spec.batch.editable_keys ?? []).map((key) => [key, item.values[key]]))
          : { ...(item.overrides ?? {}) }
    }
    const nextSteps: Record<string, Record<string, unknown>> = {}
    for (const step of spec.plan?.steps ?? []) {
      nextSel[step.step_id] = step.selected && !step.precheck_error
      nextSteps[step.step_id] = { ...(step.values ?? {}) }
    }
    setSelectedMap(nextSel)
    setItemOverrides(nextOverrides)
    setStepValues(nextSteps)
    setExpandedRowId(null)
    setFilterMode('all')
  }, [spec])

  const resultById = useMemo(() => {
    const map = new Map<string, BatchResultItem>()
    for (const entry of result?.items ?? []) map.set(entry.id, entry)
    return map
  }, [result])

  const patchFieldByKey = useMemo(() => {
    const map = new Map<string, FormFieldSpec>()
    for (const field of batch?.patch_fields ?? []) map.set(field.key, field)
    return map
  }, [batch?.patch_fields])

  const locked = readOnly || submitting

  const entries = isPlan ? (plan?.steps ?? []) : (batch?.items ?? [])
  const entryId = (entry: BatchItemSpec | PlanStepSpec) => ('item_id' in entry ? entry.item_id : entry.step_id)
  const validEntries = entries.filter((entry) => !entry.precheck_error)
  const selectedCount = validEntries.filter((entry) => selectedMap[entryId(entry)]).length
  const precheckErrorCount = entries.filter((entry) => Boolean(entry.precheck_error)).length
  const failedResultCount = (result?.items ?? []).filter((item) => item.status === 'failed').length
  const abnormalCount = precheckErrorCount + failedResultCount
  const allValidSelected = validEntries.length > 0 && selectedCount === validEntries.length

  const toggleSelectAll = (checked: boolean) => {
    setSelectedMap((prev) => {
      const next = { ...prev }
      for (const entry of validEntries) next[entryId(entry)] = checked
      return next
    })
  }

  const computeUniformDiffs = (item: BatchItemSpec): BatchDiff[] => {
    const overrides = itemOverrides[item.item_id] ?? {}
    const keys = Array.from(new Set([...activePatchKeys, ...Object.keys(overrides)]))
    const diffs: BatchDiff[] = []
    for (const key of keys) {
      const field = patchFieldByKey.get(key)
      if (!field) continue
      const hasOverride = Object.prototype.hasOwnProperty.call(overrides, key) && overrides[key] !== undefined
      const afterVal = hasOverride ? overrides[key] : commonValues[key]
      const beforeText = item.original_display?.[key] ?? formatFieldDisplay(field, item.original_values?.[key])
      const afterText = formatFieldDisplay(field, afterVal)
      diffs.push({
        key,
        label: field.label,
        before: beforeText,
        after: afterText,
        changed: beforeText !== afterText,
      })
    }
    return diffs
  }

  const handleSubmit = async () => {
    if (selectedCount === 0) return
    if (isPlan && plan) {
      await onSubmit({
        kind: 'plan',
        steps: plan.steps.map((step) => ({
          step_id: step.step_id,
          selected: Boolean(selectedMap[step.step_id] && !step.precheck_error),
          values: stepValues[step.step_id] ?? step.values,
        })),
      })
      return
    }
    if (batch) {
      await onSubmit({
        kind: 'batch',
        common_values: commonValues,
        active_patch_keys: activePatchKeys,
        items: batch.items.map((item) => ({
          item_id: item.item_id,
          selected: Boolean(selectedMap[item.item_id] && !item.precheck_error),
          overrides: itemOverrides[item.item_id] ?? {},
        })),
      })
    }
  }

  const visibleBatchItems = (batch?.items ?? []).filter((item) =>
    filterMode === 'error'
      ? Boolean(item.precheck_error) || resultById.get(item.item_id)?.status === 'failed'
      : true,
  )
  const visiblePlanSteps = (plan?.steps ?? []).filter((step) =>
    filterMode === 'error'
      ? Boolean(step.precheck_error) || resultById.get(step.step_id)?.status === 'failed'
      : true,
  )

  const inactivePatchFields = (batch?.patch_fields ?? []).filter((f) => !activePatchKeys.includes(f.key))

  return (
    <div data-testid="batch-action-view" className="flex min-h-0 flex-1 flex-col">
      <div className="min-h-0 flex-1 space-y-3 overflow-y-auto px-3.5 py-3">
        {/* 风险与保留原值提示 */}
        {(spec.notices ?? []).map((notice) => (
          <div
            key={notice}
            className={cn(
              'flex items-start gap-2 rounded-md px-2.5 py-1.5 text-xs leading-relaxed',
              spec.danger
                ? 'bg-destructive/10 text-destructive'
                : 'bg-amber-500/10 text-amber-700 dark:text-amber-400',
            )}
          >
            {spec.danger && <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />}
            <span>{notice}</span>
          </div>
        ))}

        {/* 执行结果横幅与重试失败项按钮 */}
        {readOnly && result?.can_retry_failed && onRetryFailed && (
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs">
            <span className="text-amber-800 dark:text-amber-300">
              存在 {result.failed_count ?? failedResultCount} 项执行失败，可仅针对失败项重新生成审批草稿。
            </span>
            <Button
              type="button"
              size="xs"
              variant="outline"
              disabled={retrying || submitting}
              onClick={() => void onRetryFailed()}
            >
              {retrying ? <LoaderCircle className="mr-1 size-3 animate-spin" /> : <RotateCcw className="mr-1 size-3" />}
              仅对失败项重新生成草稿
            </Button>
          </div>
        )}

        {/* 同构批量 - 统一修改字段区（uniform） */}
        {!isPlan && batch && batch.batch_mode === 'uniform' && batch.patch_fields.length > 0 && (
          <section className="space-y-2.5 rounded-lg border bg-muted/25 p-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <span className="text-xs font-medium">统一修改字段</span>
                <span className="text-[11px] text-muted-foreground">未列出的字段保留各对象原值</span>
              </div>
              {!locked && inactivePatchFields.length > 0 && (
                <Select
                  value=""
                  onValueChange={(key) => {
                    if (!key) return
                    setActivePatchKeys((prev) => (prev.includes(key) ? prev : [...prev, key]))
                  }}
                >
                  <SelectTrigger aria-label="追加修改字段" size="sm" className="h-7 bg-background text-xs">
                    <SelectValue placeholder="+ 追加修改字段…" />
                  </SelectTrigger>
                  <SelectContent align="end">
                    {inactivePatchFields.map((field) => (
                      <SelectItem key={field.key} value={field.key} className="text-xs">
                        {field.label}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              )}
            </div>

            {activePatchKeys.length === 0 ? (
              <p className="text-xs text-muted-foreground">
                当前无需填写公共参数，或可通过右上角追加要统一修改的字段。
              </p>
            ) : (
              <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                {activePatchKeys.map((key) => {
                  const field = patchFieldByKey.get(key)
                  if (!field) return null
                  const fieldId = `${idPrefix}-common-${key}`
                  return (
                    <div key={key} className="space-y-1">
                      <div className="flex items-center justify-between gap-2">
                        <Label htmlFor={fieldId} className="text-xs font-medium">
                          {field.label}
                          {field.required ? <span className="text-destructive"> *</span> : null}
                        </Label>
                        {!locked && !field.required && (
                          <button
                            type="button"
                            className="text-[11px] text-muted-foreground hover:text-destructive"
                            onClick={() => {
                              setActivePatchKeys((prev) => prev.filter((item) => item !== key))
                              setCommonValues((prev) => {
                                const next = { ...prev }
                                delete next[key]
                                return next
                              })
                            }}
                          >
                            移除
                          </button>
                        )}
                      </div>
                      <FormFieldWidget
                        field={field}
                        id={fieldId}
                        value={commonValues[key]}
                        disabled={locked}
                        onChange={(next) => setCommonValues((prev) => ({ ...prev, [key]: next }))}
                      />
                    </div>
                  )
                })}
              </div>
            )}
          </section>
        )}

        {/* 工具条：全选 + 全部/异常过滤 */}
        <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
          {!readOnly ? (
            <label className="inline-flex cursor-pointer items-center gap-1.5 font-medium select-none">
              <input
                type="checkbox"
                checked={allValidSelected}
                disabled={locked || validEntries.length === 0}
                onChange={(event) => toggleSelectAll(event.target.checked)}
              />
              <span>
                {isPlan ? '组合步骤' : '目标对象'}（已选 {selectedCount} / {entries.length}）
              </span>
            </label>
          ) : (
            <span className="font-medium">
              {isPlan ? `步骤执行明细（共 ${entries.length} 步）` : `对象执行明细（共 ${entries.length} 项）`}
            </span>
          )}
          <div className="flex items-center gap-1">
            <button
              type="button"
              className={cn(
                'rounded px-2 py-0.5 text-xs',
                filterMode === 'all' ? 'bg-muted font-medium text-foreground' : 'text-muted-foreground hover:text-foreground',
              )}
              onClick={() => setFilterMode('all')}
            >
              全部 ({entries.length})
            </button>
            {abnormalCount > 0 && (
              <button
                type="button"
                className={cn(
                  'rounded px-2 py-0.5 text-xs text-destructive',
                  filterMode === 'error' ? 'bg-destructive/10 font-medium' : 'hover:underline',
                )}
                onClick={() => setFilterMode('error')}
              >
                异常 ({abnormalCount})
              </button>
            )}
          </div>
        </div>

        {/* 同构批量列表（uniform / per_item） */}
        {!isPlan && batch && (
          <div className="divide-y rounded-lg border">
            {visibleBatchItems.map((item) => {
              const checked = Boolean(selectedMap[item.item_id])
              const res = resultById.get(item.item_id)
              const overrides = itemOverrides[item.item_id] ?? {}
              const hasOverride =
                batch.batch_mode === 'uniform' &&
                Object.keys(overrides).some((key) => overrides[key] !== undefined && overrides[key] !== '')
              const isTweaking = expandedRowId === item.item_id
              const rowErrors: Record<string, string> = { ...item.field_errors }
              for (const [errKey, errMsg] of Object.entries(serverErrors)) {
                if (errKey.startsWith(`${item.item_id}.`)) {
                  rowErrors[errKey.slice(item.item_id.length + 1)] = errMsg
                }
              }
              const diffs = batch.batch_mode === 'uniform' ? computeUniformDiffs(item) : []
              const linkPath = res?.href || item.href
              const tweakKeys = Array.from(
                new Set([
                  ...activePatchKeys,
                  ...Object.keys(overrides),
                  ...(activePatchKeys.length === 0 && Object.keys(overrides).length === 0
                    ? batch.patch_fields.slice(0, 4).map((f) => f.key)
                    : []),
                ]),
              )

              return (
                <div
                  key={item.item_id}
                  data-testid={`batch-item-${item.item_id}`}
                  className={cn(
                    'space-y-1.5 p-2.5 text-xs transition-colors',
                    item.precheck_error && 'bg-destructive/5',
                    !checked && !item.precheck_error && !res && 'opacity-60',
                  )}
                >
                  <div className="flex items-start gap-2">
                    <input
                      type="checkbox"
                      aria-label={`选择 ${item.title}`}
                      className="mt-0.5 shrink-0"
                      checked={checked}
                      disabled={locked || Boolean(item.precheck_error)}
                      onChange={(event) =>
                        setSelectedMap((prev) => ({ ...prev, [item.item_id]: event.target.checked }))
                      }
                    />
                    <div className="min-w-0 flex-1 space-y-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground">
                          {item.key_label}
                        </span>
                        <span className="truncate font-medium text-foreground">{item.title}</span>
                        {hasOverride && (
                          <Badge
                            variant="outline"
                            className="h-4 border-amber-500/40 px-1 text-[10px] text-amber-700 dark:text-amber-400"
                          >
                            已单行微调
                          </Badge>
                        )}
                        <span className="ml-auto flex items-center gap-1.5">
                          <ResultBadge item={res} precheckError={item.precheck_error} />
                          {linkPath && onOpenTask && (
                            <button
                              type="button"
                              title="查看对象"
                              className="inline-flex items-center text-muted-foreground hover:text-primary"
                              onClick={() => onOpenTask(linkPath)}
                            >
                              <ExternalLink className="size-3" />
                            </button>
                          )}
                        </span>
                      </div>
                      {item.subtitle && <div className="text-[11px] text-muted-foreground">{item.subtitle}</div>}
                      {item.precheck_error && (
                        <div className="font-medium text-destructive">{item.precheck_error}</div>
                      )}

                      {/* uniform 模式的实时 Diff 预览 */}
                      {!item.precheck_error && batch.batch_mode === 'uniform' && diffs.length > 0 && (
                        <div className="flex flex-wrap gap-1 pt-0.5">
                          {diffs.map((diff) => (
                            <span
                              key={diff.key}
                              className={cn(
                                'inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[11px]',
                                diff.changed ? 'bg-primary/10 text-foreground' : 'bg-muted text-muted-foreground',
                              )}
                            >
                              <span className="text-muted-foreground">{diff.label}:</span>
                              <span className={cn(diff.changed && 'line-through text-muted-foreground')}>
                                {diff.before}
                              </span>
                              {diff.changed && (
                                <>
                                  <span className="text-muted-foreground">→</span>
                                  <span className="font-medium">{diff.after}</span>
                                </>
                              )}
                            </span>
                          ))}
                        </div>
                      )}

                      {/* per_item 模式的逐行独立编辑控件 */}
                      {!item.precheck_error && batch.batch_mode === 'per_item' && (
                        <div className="grid grid-cols-1 gap-2 pt-1 sm:grid-cols-2">
                          {batch.editable_keys.map((key) => {
                            const field = patchFieldByKey.get(key)
                            if (!field) return null
                            const fieldId = `${idPrefix}-${item.item_id}-${key}`
                            const val = overrides[key]
                            const err = rowErrors[key]
                            return (
                              <div key={key} className="space-y-1">
                                <div className="flex items-center justify-between gap-2 text-[11px]">
                                  <Label htmlFor={fieldId} className="text-[11px] text-muted-foreground">
                                    {field.label}
                                    {field.required ? <span className="text-destructive"> *</span> : null}
                                  </Label>
                                  <span className="truncate text-muted-foreground">
                                    原：{item.original_display?.[key] ?? '（空）'}
                                  </span>
                                </div>
                                <FormFieldWidget
                                  field={field}
                                  id={fieldId}
                                  value={val}
                                  invalid={Boolean(err)}
                                  disabled={locked || !checked}
                                  onChange={(next) =>
                                    setItemOverrides((prev) => ({
                                      ...prev,
                                      [item.item_id]: { ...(prev[item.item_id] ?? {}), [key]: next },
                                    }))
                                  }
                                />
                                {err && <p className="text-[11px] text-destructive">{err}</p>}
                              </div>
                            )
                          })}
                        </div>
                      )}

                      {/* 单行校验错误（uniform 模式） */}
                      {!item.precheck_error &&
                        batch.batch_mode === 'uniform' &&
                        Object.keys(rowErrors).length > 0 && (
                          <div className="space-y-0.5 text-[11px] text-destructive">
                            {Object.entries(rowErrors).map(([k, msg]) => (
                              <div key={k}>
                                {patchFieldByKey.get(k)?.label ?? k}：{msg}
                              </div>
                            ))}
                          </div>
                        )}

                      {/* 执行结果说明 */}
                      {res?.message && (
                        <div
                          className={cn(
                            'pt-0.5 text-[11px]',
                            res.status === 'failed' ? 'text-destructive' : 'text-muted-foreground',
                          )}
                        >
                          {res.message}
                        </div>
                      )}
                    </div>

                    {/* uniform 模式下的单行“微调”按钮 */}
                    {!locked && !item.precheck_error && batch.batch_mode === 'uniform' && batch.patch_fields.length > 0 && (
                      <Button
                        type="button"
                        size="xs"
                        variant="outline"
                        className="shrink-0 gap-1"
                        onClick={() => setExpandedRowId((prev) => (prev === item.item_id ? null : item.item_id))}
                      >
                        <SlidersHorizontal className="size-3" />
                        {isTweaking ? '收起' : '微调'}
                      </Button>
                    )}
                  </div>

                  {/* 单行微调展开面板 */}
                  {!locked && isTweaking && batch.batch_mode === 'uniform' && (
                    <div className="ml-6 space-y-2 rounded-md border bg-muted/25 p-2.5">
                      <div className="flex items-center justify-between gap-2 text-[11px]">
                        <span className="font-medium">单行覆写（仅对 {item.key_label} 生效）</span>
                        {hasOverride && (
                          <button
                            type="button"
                            className="text-muted-foreground hover:text-destructive"
                            onClick={() =>
                              setItemOverrides((prev) => ({
                                ...prev,
                                [item.item_id]: {},
                              }))
                            }
                          >
                            恢复跟随统一值
                          </button>
                        )}
                      </div>
                      <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                        {tweakKeys.map((key) => {
                          const field = patchFieldByKey.get(key)
                          if (!field) return null
                          const fieldId = `${idPrefix}-override-${item.item_id}-${key}`
                          const curVal = Object.prototype.hasOwnProperty.call(overrides, key)
                            ? overrides[key]
                            : commonValues[key]
                          return (
                            <div key={key} className="space-y-1">
                              <Label htmlFor={fieldId} className="text-[11px] text-muted-foreground">
                                {field.label}
                              </Label>
                              <FormFieldWidget
                                field={field}
                                id={fieldId}
                                value={curVal}
                                disabled={locked}
                                onChange={(next) =>
                                  setItemOverrides((prev) => ({
                                    ...prev,
                                    [item.item_id]: { ...(prev[item.item_id] ?? {}), [key]: next },
                                  }))
                                }
                              />
                            </div>
                          )
                        })}
                      </div>
                    </div>
                  )}
                </div>
              )
            })}
          </div>
        )}

        {/* 异构多步组合计划（plan） */}
        {isPlan && plan && (
          <div className="space-y-2">
            {visiblePlanSteps.map((step) => {
              const checked = Boolean(selectedMap[step.step_id])
              const res = resultById.get(step.step_id)
              const vals = stepValues[step.step_id] ?? step.values
              const showAll = Boolean(expandedStepAllFields[step.step_id])
              const fieldList = showAll
                ? step.fields
                : step.fields.filter((f) => step.touched_keys.includes(f.key))
              const hasMoreFields = step.fields.length > fieldList.length
              const stepErrors: Record<string, string> = { ...step.field_errors }
              for (const [errKey, errMsg] of Object.entries(serverErrors)) {
                if (errKey.startsWith(`${step.step_id}.`)) {
                  stepErrors[errKey.slice(step.step_id.length + 1)] = errMsg
                }
              }

              return (
                <div
                  key={step.step_id}
                  data-testid={`plan-step-${step.step_id}`}
                  className={cn(
                    'space-y-2 rounded-lg border p-2.5 text-xs',
                    step.danger && 'border-destructive/35',
                    step.precheck_error && 'bg-destructive/5',
                    !checked && !step.precheck_error && !res && 'opacity-60',
                  )}
                >
                  <div className="flex flex-wrap items-center gap-1.5">
                    <input
                      type="checkbox"
                      aria-label={`选择步骤 ${step.order} ${step.command_label}`}
                      checked={checked}
                      disabled={locked || Boolean(step.precheck_error)}
                      onChange={(event) =>
                        setSelectedMap((prev) => ({ ...prev, [step.step_id]: event.target.checked }))
                      }
                    />
                    <span className="inline-flex size-5 items-center justify-center rounded-full bg-muted font-mono text-[11px] font-medium">
                      {step.order}
                    </span>
                    <span className="font-medium text-foreground">{step.command_label}</span>
                    <code className="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                      {step.command_id}
                    </code>
                    {step.danger && (
                      <Badge variant="destructive" className="h-4 px-1 text-[10px]">
                        高风险
                      </Badge>
                    )}
                    <span className="ml-auto flex items-center gap-1.5">
                      <ResultBadge item={res} precheckError={step.precheck_error} />
                      {(res?.href || step.href) && onOpenTask && (
                        <button
                          type="button"
                          title="查看对象"
                          className="inline-flex items-center text-muted-foreground hover:text-primary"
                          onClick={() => onOpenTask((res?.href || step.href)!)}
                        >
                          <ExternalLink className="size-3" />
                        </button>
                      )}
                    </span>
                  </div>

                  <div className="ml-6 text-[11px] text-muted-foreground">
                    目标：{step.target_label}
                    {step.target_subtitle ? ` · ${step.target_subtitle}` : ''}
                  </div>

                  {step.precheck_error ? (
                    <div className="ml-6 font-medium text-destructive">{step.precheck_error}</div>
                  ) : (
                    fieldList.length > 0 && (
                      <div className="ml-6 grid grid-cols-1 gap-2 sm:grid-cols-2">
                        {fieldList.map((field) => {
                          const fieldId = `${idPrefix}-${step.step_id}-${field.key}`
                          const err = stepErrors[field.key]
                          return (
                            <div key={field.key} className="space-y-1">
                              <div className="flex items-center justify-between gap-2 text-[11px]">
                                <Label htmlFor={fieldId} className="text-[11px] text-muted-foreground">
                                  {field.label}
                                  {field.required ? <span className="text-destructive"> *</span> : null}
                                </Label>
                                <span className="truncate text-muted-foreground">
                                  原：{step.original_display?.[field.key] ?? '（空）'}
                                </span>
                              </div>
                              <FormFieldWidget
                                field={field}
                                id={fieldId}
                                value={vals[field.key]}
                                invalid={Boolean(err)}
                                disabled={locked || !checked}
                                onChange={(next) =>
                                  setStepValues((prev) => ({
                                    ...prev,
                                    [step.step_id]: { ...(prev[step.step_id] ?? {}), [field.key]: next },
                                  }))
                                }
                              />
                              {err && <p className="text-[11px] text-destructive">{err}</p>}
                            </div>
                          )
                        })}
                      </div>
                    )
                  )}

                  {!locked && !step.precheck_error && (hasMoreFields || showAll) && (
                    <div className="ml-6">
                      <button
                        type="button"
                        className="text-[11px] text-muted-foreground hover:text-foreground"
                        onClick={() =>
                          setExpandedStepAllFields((prev) => ({ ...prev, [step.step_id]: !showAll }))
                        }
                      >
                        {showAll ? '仅看改动字段' : `展开全部字段（共 ${step.fields.length} 项）`}
                      </button>
                    </div>
                  )}

                  {res?.message && (
                    <div
                      className={cn(
                        'ml-6 text-[11px]',
                        res.status === 'failed' ? 'text-destructive' : 'text-muted-foreground',
                      )}
                    >
                      {res.message}
                    </div>
                  )}
                </div>
              )
            })}
          </div>
        )}
      </div>

      {/* 底部唯一确认栏 */}
      {!readOnly && (
        <div className="flex shrink-0 items-center justify-between gap-2 border-t bg-muted/30 px-3.5 py-2">
          <span className="truncate text-xs text-muted-foreground">
            已选 <strong className="text-foreground">{selectedCount}</strong> / {entries.length}{' '}
            {isPlan ? '步' : '项'}
            {precheckErrorCount > 0 ? ` · ${precheckErrorCount} 项预检不可执行` : ''}
          </span>
          <div className="flex shrink-0 items-center gap-2">
            <Button type="button" size="sm" variant="outline" disabled={submitting} onClick={onCancel}>
              取消
            </Button>
            <Button
              type="button"
              size="sm"
              variant={spec.danger ? 'destructive' : 'default'}
              disabled={submitting || selectedCount === 0}
              className={cn(spec.danger && 'bg-destructive text-white hover:bg-destructive/90 dark:bg-destructive/80')}
              onClick={() => void handleSubmit()}
            >
              {submitting && <LoaderCircle data-icon="inline-start" className="animate-spin" />}
              {spec.submit_label}（{selectedCount} {isPlan ? '步' : '项'}）
            </Button>
          </div>
        </div>
      )}
    </div>
  )
}
