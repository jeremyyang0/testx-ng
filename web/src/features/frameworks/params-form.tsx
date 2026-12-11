import type { FrameworkParamDef } from '@/lib/types'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { Checkbox } from '@/components/ui/checkbox'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { HelpTip } from '@/shared/help-tip'

type OptionItem = { label: string; value: string }

function normalizeOptions(options?: FrameworkParamDef['options']): OptionItem[] {
  if (!options || options.length === 0) return []
  return options.map((opt) => {
    if (typeof opt === 'object' && opt !== null && 'value' in opt) {
      return { label: String(opt.label ?? opt.value), value: String(opt.value) }
    }
    return { label: String(opt), value: String(opt) }
  })
}

export function buildDefaultParamValues(params?: FrameworkParamDef[]): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  for (const p of params || []) {
    if (p.default_value !== undefined && p.default_value !== null && p.default_value !== '') {
      out[p.key] = p.default_value
    } else if (p.field_type === 'boolean') {
      out[p.key] = false
    } else if (p.field_type === 'multi_select') {
      out[p.key] = []
    }
  }
  return out
}

export function validateFrameworkParams(
  params: FrameworkParamDef[] | undefined,
  values: Record<string, unknown>,
): string | null {
  for (const p of params || []) {
    const v = values[p.key]
    const empty = v === undefined || v === null || v === '' || (Array.isArray(v) && v.length === 0)
    if (p.required && empty) {
      return `请填写必填框架参数：${p.label} (${p.key})`
    }
    if (!empty && p.field_type === 'int') {
      const n = Number(v)
      if (!Number.isFinite(n) || !Number.isInteger(n)) {
        return `参数「${p.label}」必须为整数`
      }
    }
    if (!empty && p.field_type === 'float') {
      const n = Number(v)
      if (!Number.isFinite(n)) {
        return `参数「${p.label}」必须为有效数字`
      }
    }
  }
  return null
}

export function compactFrameworkParams(
  params: FrameworkParamDef[] | undefined,
  values: Record<string, unknown>,
): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  for (const p of params || []) {
    const v = values[p.key]
    if (v === undefined || v === null || v === '') continue
    if (Array.isArray(v) && v.length === 0) continue
    if (p.field_type === 'int') {
      const n = Number(v)
      if (Number.isFinite(n)) out[p.key] = Math.trunc(n)
    } else if (p.field_type === 'float') {
      const n = Number(v)
      if (Number.isFinite(n)) out[p.key] = n
    } else if (p.field_type === 'boolean') {
      if (Boolean(v)) out[p.key] = true
    } else {
      out[p.key] = typeof v === 'string' ? v.trim() : v
    }
  }
  return out
}

export function FrameworkParamsForm({
  frameworkName,
  projectSelected = true,
  params,
  values,
  onChange,
}: {
  frameworkName?: string
  projectSelected?: boolean
  params?: FrameworkParamDef[]
  values: Record<string, unknown>
  onChange: (next: Record<string, unknown>) => void
}) {
  if (!projectSelected) {
    return (
      <div className="rounded-lg border border-dashed px-3.5 py-3 text-xs text-muted-foreground">
        请先在「基本信息」中选择所属项目，系统将自动加载对应框架的参数配置项
      </div>
    )
  }

  if (!params || params.length === 0) {
    return (
      <div className="rounded-lg border border-dashed px-3.5 py-3 text-xs text-muted-foreground">
        当前框架{frameworkName ? `「${frameworkName}」` : ''}暂未定义参数，可在「框架管理 → 框架参数」中添加
      </div>
    )
  }

  const sorted = [...params].sort((a, b) => (a.sort_order ?? 0) - (b.sort_order ?? 0))
  const setVal = (key: string, val: unknown) => onChange({ ...values, [key]: val })

  return (
    <div className="space-y-3 border-y py-3.5">
      <div className="flex items-center gap-1.5 text-sm font-medium">
        <span>{frameworkName ? `${frameworkName} 参数配置` : '框架参数'}</span>
        <span className="text-xs font-normal text-muted-foreground">（{sorted.length}）</span>
        <HelpTip content="根据所选项目绑定的框架参数表自动生成配置项；运行时自动按适用阶段拼装为 CLI 参数注入 {{cli_args}}，并同步写入 TESTX_EXECUTION_SPEC_FILE。" />
      </div>
      <div className="grid gap-3 sm:grid-cols-2">
        {sorted.map((p) => {
          const opts = normalizeOptions(p.options)
          const currentVal = values[p.key]

          if (p.field_type === 'boolean') {
            return (
              <div key={p.key} className="flex h-9 items-center justify-between self-end rounded-md border px-3">
                <span className="inline-flex items-center gap-1.5 text-sm font-medium">
                  <span>{p.label}</span>
                  <span className="font-mono text-xs font-normal text-muted-foreground">{p.key}</span>
                  {p.required && <span className="text-destructive">*</span>}
                  {p.description && <HelpTip content={p.description} />}
                </span>
                <Switch checked={Boolean(currentVal)} onCheckedChange={(v) => setVal(p.key, v)} />
              </div>
            )
          }

          if (p.field_type === 'multi_select') {
            const selected = Array.isArray(currentVal) ? currentVal.map(String) : []
            const toggle = (val: string, checked: boolean) => {
              setVal(p.key, checked ? Array.from(new Set([...selected, val])) : selected.filter((x) => x !== val))
            }
            return (
              <div key={p.key} className="space-y-1.5 sm:col-span-2">
                <Label className="inline-flex items-center gap-1.5 text-sm">
                  <span>{p.label}</span>
                  <span className="font-mono text-xs font-normal text-muted-foreground">{p.key}</span>
                  {p.required && <span className="text-destructive">*</span>}
                  {p.description && <HelpTip content={p.description} />}
                </Label>
                <div className="flex flex-wrap gap-3 rounded-md border px-3 py-2">
                  {opts.map((opt) => (
                    <label key={opt.value} className="flex cursor-pointer items-center gap-1.5 text-xs">
                      <Checkbox
                        checked={selected.includes(opt.value)}
                        onCheckedChange={(v) => toggle(opt.value, Boolean(v))}
                      />
                      {opt.label}
                    </label>
                  ))}
                </div>
              </div>
            )
          }

          if (p.field_type === 'select' || opts.length > 0) {
            return (
              <div key={p.key} className="space-y-1.5">
                <Label className="inline-flex items-center gap-1.5 text-sm">
                  <span>{p.label}</span>
                  <span className="font-mono text-xs font-normal text-muted-foreground">{p.key}</span>
                  {p.required && <span className="text-destructive">*</span>}
                  {p.description && <HelpTip content={p.description} />}
                </Label>
                <Select
                  value={currentVal === undefined || currentVal === null || currentVal === '' ? '__empty__' : String(currentVal)}
                  onValueChange={(v) => setVal(p.key, v === '__empty__' ? '' : v)}
                >
                  <SelectTrigger className="w-full">
                    <SelectValue placeholder={`选择 ${p.label}`} />
                  </SelectTrigger>
                  <SelectContent>
                    {!p.required && <SelectItem value="__empty__">不指定</SelectItem>}
                    {opts.map((opt) => (
                      <SelectItem key={opt.value} value={opt.value}>
                        {opt.label}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            )
          }

          return (
            <div key={p.key} className="space-y-1.5">
              <Label className="inline-flex items-center gap-1.5 text-sm">
                <span>{p.label}</span>
                <span className="font-mono text-xs font-normal text-muted-foreground">{p.key}</span>
                {p.required && <span className="text-destructive">*</span>}
                {p.description && <HelpTip content={p.description} />}
              </Label>
              <Input
                type={p.field_type === 'int' || p.field_type === 'float' ? 'number' : 'text'}
                step={p.field_type === 'float' ? 'any' : 1}
                value={currentVal === undefined || currentVal === null ? '' : String(currentVal)}
                onChange={(e) => setVal(p.key, e.target.value)}
                placeholder={p.description || p.key}
              />
            </div>
          )
        })}
      </div>
    </div>
  )
}
