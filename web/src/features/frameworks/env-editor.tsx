import { Plus, Trash2 } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'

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
