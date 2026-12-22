import { useState } from 'react'
import { Plus, RotateCcw, X } from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Field, FieldDescription, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import type { KbChunkStrategy } from './types'

export const CHUNK_STRATEGIES: ReadonlyArray<{
  value: KbChunkStrategy
  label: string
  hint: string
}> = [
  {
    value: 'auto',
    label: '自动（推荐）',
    hint: '文档分析器自动判定：含 Markdown 标题走“按标题切分”，含编号章节/分页符走“结构感知”，否则回退“按长度切分”。',
  },
  {
    value: 'heading',
    label: '按标题切分',
    hint: '在 Markdown 标题（#、##、### 或 Setext 下划线标题）边界处切分，每块自动携带完整标题路径（heading_path），空父标题自动归并。',
  },
  {
    value: 'heuristic',
    label: '结构感知',
    hint: '识别分页符、中文章节（第一章/一、）、数字大纲（1.2 ）和全大写英文标题，适合无 Markdown 标题的 PDF/Word。',
  },
  {
    value: 'legacy',
    label: '按长度切分',
    hint: '忽略文档标题结构，纯按字符上限、重叠长度和分隔符优先级连续切分，适合纯日志或无结构文档。',
  },
]

export const DEFAULT_SEPARATORS = ['\n\n', '\n', '。', '！', '？', '；', '.', '!', '?', ';']

const SEPARATOR_LABELS: Record<string, string> = {
  '\n\n': '双换行 \\n\\n',
  '\n': '单换行 \\n',
  '。': '中文句号 。',
  '！': '感叹号 ！',
  '？': '问号 ？',
  '；': '中文分号 ；',
  '.': '英文句号 .',
  '!': '英文感叹号 !',
  '?': '英文问号 ?',
  ';': '英文分号 ;',
  ' ': '空格',
}

const SEPARATOR_CHOICES = [...DEFAULT_SEPARATORS, ' ']

function formatSeparatorLabel(val: string): string {
  return SEPARATOR_LABELS[val] ?? JSON.stringify(val).slice(1, -1)
}

function parseSeparatorInput(raw: string): string {
  return raw.replace(/\\n/g, '\n').replace(/\\t/g, '\t')
}

export interface ChunkingFieldsValue {
  chunk_strategy: string
  heading_max_level: number
  separators: string[]
  chunk_size: number
  chunk_overlap: number
  parent_child_enabled: boolean
  parent_chunk_size: number
}

export function ChunkStrategyFields({
  value,
  onChange,
  disabled = false,
}: {
  value: ChunkingFieldsValue
  onChange: (patch: Partial<ChunkingFieldsValue>) => void
  disabled?: boolean
}) {
  const [customSep, setCustomSep] = useState('')
  const strategy = (value.chunk_strategy || 'auto') as KbChunkStrategy
  const strategyInfo = CHUNK_STRATEGIES.find((s) => s.value === strategy) ?? CHUNK_STRATEGIES[0]
  const separators = value.separators?.length ? value.separators : DEFAULT_SEPARATORS
  const restSeps = SEPARATOR_CHOICES.filter((s) => !separators.includes(s))
  const showHeadingLevel = strategy === 'heading' || strategy === 'auto'

  const addSep = (sep: string) => {
    if (!sep || separators.includes(sep) || separators.length >= 20) return
    onChange({ separators: [...separators, sep] })
  }

  return (
    <div className="flex flex-col gap-4" data-testid="chunk-strategy-fields">
      <FieldGroup className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <Field>
          <FieldLabel>分块策略</FieldLabel>
          <Select
            disabled={disabled}
            value={strategy}
            onValueChange={(v) => onChange({ chunk_strategy: v as KbChunkStrategy })}
          >
            <SelectTrigger className="w-full" data-testid="kb-chunk-strategy-select">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {CHUNK_STRATEGIES.map((s) => (
                <SelectItem key={s.value} value={s.value}>
                  {s.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <FieldDescription>{strategyInfo.hint}</FieldDescription>
        </Field>

        {showHeadingLevel && (
          <Field>
            <FieldLabel>按标题切分最大层级</FieldLabel>
            <Select
              disabled={disabled}
              value={String(value.heading_max_level || 6)}
              onValueChange={(v) => onChange({ heading_max_level: Number(v) || 6 })}
            >
              <SelectTrigger className="w-full" data-testid="kb-heading-level-select">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="1">仅按一级标题（H1）切分</SelectItem>
                <SelectItem value="2">按 H1 ~ H2 切分（H3 及以下保留在节内）</SelectItem>
                <SelectItem value="3">按 H1 ~ H3 切分（推荐长技术手册）</SelectItem>
                <SelectItem value="4">按 H1 ~ H4 切分</SelectItem>
                <SelectItem value="5">按 H1 ~ H5 切分</SelectItem>
                <SelectItem value="6">全部标题（H1 ~ H6，默认）</SelectItem>
              </SelectContent>
            </Select>
            <FieldDescription>
              控制标题边界切分粒度，避免低级小标题将连贯内容过度切碎。
            </FieldDescription>
          </Field>
        )}
      </FieldGroup>

      <FieldGroup className="grid grid-cols-1 gap-4 sm:grid-cols-3">
        <Field>
          <FieldLabel>{value.parent_child_enabled ? '子分块大小（字符）' : '分块大小（字符）'}</FieldLabel>
          <Input
            disabled={disabled}
            type="number"
            min={100}
            max={10000}
            value={value.chunk_size}
            onChange={(e) => onChange({ chunk_size: Number(e.target.value) || 800 })}
          />
          <FieldDescription>100 ~ 10000 字符；单节超长时按此上限细分。</FieldDescription>
        </Field>
        <Field>
          <FieldLabel>分块重叠（字符）</FieldLabel>
          <Input
            disabled={disabled}
            type="number"
            min={0}
            max={5000}
            value={value.chunk_overlap}
            onChange={(e) => onChange({ chunk_overlap: Number(e.target.value) || 0 })}
          />
          <FieldDescription>建议设为分块大小的 10% ~ 15%。</FieldDescription>
        </Field>
        <Field>
          <FieldLabel>父分块大小（字符）</FieldLabel>
          <Input
            disabled={disabled || !value.parent_child_enabled}
            type="number"
            min={400}
            max={12000}
            value={value.parent_chunk_size}
            onChange={(e) => onChange({ parent_chunk_size: Number(e.target.value) || 2400 })}
          />
          <FieldDescription>开启父子分块后，命中子块将携带对应父块给模型。</FieldDescription>
        </Field>
      </FieldGroup>

      <Field>
        <FieldLabel>分隔符优先级</FieldLabel>
        <div className="flex flex-col gap-2">
          <div className="flex min-h-9 flex-wrap items-center gap-1.5 rounded-md border bg-background px-2 py-1.5">
            {separators.map((item, idx) => (
              <Badge key={item} variant="secondary" className="gap-1 font-mono text-[11px] font-normal">
                <span className="text-muted-foreground">{idx + 1}</span>
                {formatSeparatorLabel(item)}
                {!disabled && (
                  <button
                    type="button"
                    aria-label={`移除分隔符 ${formatSeparatorLabel(item)}`}
                    className="rounded-sm opacity-60 hover:opacity-100"
                    onClick={() => onChange({ separators: separators.filter((s) => s !== item) })}
                  >
                    <X className="size-3" />
                  </button>
                )}
              </Badge>
            ))}
          </div>
          {!disabled && (
            <div className="flex flex-wrap items-center gap-1.5">
              {restSeps.map((sep) => (
                <Button
                  key={sep}
                  type="button"
                  size="xs"
                  variant="outline"
                  className="font-mono text-[11px]"
                  onClick={() => addSep(sep)}
                >
                  <Plus className="size-3" /> {formatSeparatorLabel(sep)}
                </Button>
              ))}
              <Input
                value={customSep}
                onChange={(e) => setCustomSep(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault()
                    addSep(parseSeparatorInput(customSep))
                    setCustomSep('')
                  }
                }}
                placeholder="自定义如 \n---"
                className="h-7 w-32 font-mono text-xs"
              />
              <Button
                type="button"
                size="xs"
                variant="ghost"
                disabled={!customSep}
                onClick={() => {
                  addSep(parseSeparatorInput(customSep))
                  setCustomSep('')
                }}
              >
                添加
              </Button>
              <Button
                type="button"
                size="xs"
                variant="ghost"
                onClick={() => onChange({ separators: [...DEFAULT_SEPARATORS] })}
              >
                <RotateCcw className="size-3" /> 恢复默认
              </Button>
            </div>
          )}
        </div>
        <FieldDescription>单节超过分块上限时按此顺序优先在自然边界处切分（默认：双换行 → 单换行 → 句末标点）。</FieldDescription>
      </Field>
    </div>
  )
}
