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
    if (!p.required) continue
    const v = values[p.key]
    if (v === undefined || v === null || v === '' || (Array.isArray(v) && v.length === 0)) {
      return `请填写必填框架参数：${p.label} (${p.key})`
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
      out[p.key] = Boolean(v)
    } else {
      out[p.key] = v
    }
  }
  return out
}

export function FrameworkParamsForm({
  params,
  values,
  onChange,
}: {
  params?: FrameworkParamDef[]
  values: Record<string, unknown>
  onChange: (next: Record<string, unknown>) => void
}) {
  if (!params || params.length === 0) return null

  const sorted = [...params].sort((a, b) => (a.sort_order ?? 0) - (b.sort_order ?? 0))
  const setVal = (key: string, val: unknown) => onChange({ ...values, [key]: val })

  return (
    <div className="space-y-3 rounded-lg border p-3">
      <div className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
        框架参数（{sorted.length}）
        <HelpTip content="根据所选项目绑定的框架元数据自动渲染；提交时随任务 params 写入 TESTX_SPEC_FILE 供测试框架消费。" />
      </div>
      <div className="grid gap-3 sm:grid-cols-2">
        {sorted.map((p) => {
          const opts = normalizeOptions(p.options)
          const currentVal = values[p.key]

          if (p.field_type === 'boolean') {
            return (
              <div key={p.key} className="flex items-center justify-between rounded-md border px-3 py-2">
                <span className="inline-flex items-center gap-1 text-xs font-medium">
                  {p.label}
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
                <Label className="inline-flex items-center gap-1 text-xs">
                  {p.label}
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

          if (opts.length > 0) {
            return (
              <div key={p.key} className="space-y-1.5">
                <Label className="inline-flex items-center gap-1 text-xs">
                  {p.label}
                  {p.required && <span className="text-destructive">*</span>}
                  {p.description && <HelpTip content={p.description} />}
                </Label>
                <Select
                  value={currentVal === undefined || currentVal === null || currentVal === '' ? '__empty__' : String(currentVal)}
                  onValueChange={(v) => setVal(p.key, v === '__empty__' ? '' : v)}
                >
                  <SelectTrigger className="h-9">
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
              <Label className="inline-flex items-center gap-1 text-xs">
                {p.label}
                {p.required && <span className="text-destructive">*</span>}
                {p.description && <HelpTip content={p.description} />}
              </Label>
              <Input
                type={p.field_type === 'int' || p.field_type === 'float' ? 'number' : 'text'}
                step={p.field_type === 'float' ? 'any' : 1}
                value={currentVal === undefined || currentVal === null ? '' : String(currentVal)}
                onChange={(e) => setVal(p.key, e.target.value)}
                placeholder={p.key}
                className="h-9 text-xs"
              />
            </div>
          )
        })}
      </div>
    </div>
  )
}
