import { MoreHorizontal, Plus, Trash2 } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import { HelpTip } from '@/shared/help-tip'
import { ShellSelect, type ShellMode, type ShellScope } from '@/shared/shell-select'

export interface EnvEntry {
  key: string
  value: string
}

export function recordToEnvEntries(env?: Record<string, string>): EnvEntry[] {
  if (!env) return []
  return Object.entries(env).map(([key, value]) => ({ key, value: String(value ?? '') }))
}

export function envEntriesToRecord(entries: EnvEntry[]): Record<string, string> | undefined {
  const out: Record<string, string> = {}
  for (const item of entries) {
    const k = item.key.trim()
    if (!k) continue
    out[k] = item.value
  }
  return Object.keys(out).length > 0 ? out : undefined
}

export function countValidEnv(entries: EnvEntry[]): number {
  return entries.filter((e) => e.key.trim() !== '').length
}

export function EnvMapEditor({
  entries,
  onChange,
  keyPlaceholder = 'ENV_KEY',
  valuePlaceholder = '值（支持 {{params.*}}）',
}: {
  entries: EnvEntry[]
  onChange: (next: EnvEntry[]) => void
  keyPlaceholder?: string
  valuePlaceholder?: string
}) {
  const update = (idx: number, patch: Partial<EnvEntry>) => {
    onChange(entries.map((item, i) => (i === idx ? { ...item, ...patch } : item)))
  }
  const remove = (idx: number) => {
    onChange(entries.filter((_, i) => i !== idx))
  }
  const add = () => {
    onChange([...entries, { key: '', value: '' }])
  }

  return (
    <div className="space-y-2">
      {entries.map((item, idx) => (
        <div key={idx} className="flex items-center gap-2">
          <Input
            value={item.key}
            onChange={(e) => update(idx, { key: e.target.value })}
            placeholder={keyPlaceholder}
            className="h-8 w-44 shrink-0 font-mono text-xs"
          />
          <Input
            value={item.value}
            onChange={(e) => update(idx, { value: e.target.value })}
            placeholder={valuePlaceholder}
            className="h-8 flex-1 font-mono text-xs"
          />
          <Button
            type="button"
            size="icon"
            variant="ghost"
            className="size-8 shrink-0 text-muted-foreground hover:text-destructive"
            onClick={() => remove(idx)}
            aria-label="删除环境变量"
          >
            <Trash2 className="size-3.5" />
          </Button>
        </div>
      ))}
      <Button type="button" size="sm" variant="outline" className="h-7 text-xs" onClick={add}>
        <Plus className="mr-1 size-3.5" /> 添加环境变量
      </Button>
    </div>
  )
}

export function ScriptWithEnvField({
  label,
  tip,
  value,
  onChange,
  envCount,
  onOpenEnv,
  placeholder,
  rows = 3,
  shell,
  shellScope = 'any',
  onShellChange,
}: {
  label: string
  tip: string
  value: string
  onChange: (next: string) => void
  envCount: number
  onOpenEnv: () => void
  placeholder: string
  rows?: number
  shell?: string
  shellScope?: ShellScope
  onShellChange?: (next: ShellMode) => void
}) {
  return (
    <div className="space-y-1.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <Label className="inline-flex items-center gap-1.5 text-sm font-medium">
          {label}
          <HelpTip content={tip} />
        </Label>
        {onShellChange && (
          <ShellSelect
            scope={shellScope}
            value={shell}
            onChange={onShellChange}
            ariaLabel={`${label}命令行模式`}
          />
        )}
      </div>
      <div className="flex items-start gap-1.5">
        <Textarea
          rows={rows}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          placeholder={placeholder}
          className="min-h-[68px] flex-1 font-mono text-xs leading-relaxed"
        />
        <Button
          type="button"
          variant={envCount > 0 ? 'secondary' : 'outline'}
          size="icon"
          className="relative size-9 shrink-0"
          title={envCount > 0 ? `配置${label}环境变量（已配置 ${envCount} 项）` : `配置${label}环境变量`}
          aria-label={`配置${label}环境变量`}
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
    </div>
  )
}

export function EnvPopupDialog({
  open,
  title,
  entries,
  onChange,
  onClose,
}: {
  open: boolean
  title: string
  entries: EnvEntry[]
  onChange: (next: EnvEntry[]) => void
  onClose: () => void
}) {
  return (
    <Dialog open={open} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-1.5">
            环境变量 · {title}
            <HelpTip content="运行时默认继承测试机系统环境变量，仅当变量名重名时使用此处配置覆盖（优先级：系统 < 全局 < 阶段专属）；值支持 {{params.*}} 模板占位符。" />
          </DialogTitle>
        </DialogHeader>
        <div className="max-h-[55vh] overflow-y-auto py-2 pr-1">
          <EnvMapEditor entries={entries} onChange={onChange} />
        </div>
        <DialogFooter>
          <Button type="button" onClick={onClose}>
            完成
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
