import { useState } from 'react'
import { MoreHorizontal, Plus, Trash2 } from 'lucide-react'
import type { FrameworkParamDef, ParamApplyStage, ParamFieldType } from '@/lib/types'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Textarea } from '@/components/ui/textarea'
import { HelpTip } from '@/shared/help-tip'

const PARAM_KEY_RE = /^(-{1,2})?[A-Za-z0-9_][A-Za-z0-9_.-]*$/

export interface ParamRowDraft {
  uid: string
  label: string
  key: string
  description: string
  field_type: ParamFieldType
  required: boolean
  apply_stage: ParamApplyStage
  default_text: string
  default_bool: boolean
  options: string[]
  sort_order: number
  clear_on_retry: boolean
}

let uidSeq = 1
function nextUid() {
  uidSeq += 1
  return `param-row-${uidSeq}`
}

function optionToString(opt: unknown): string {
  if (typeof opt === 'object' && opt !== null && 'value' in opt) {
    return String((opt as { value: unknown }).value)
  }
  return String(opt ?? '')
}

export function paramsToDrafts(params?: FrameworkParamDef[]): ParamRowDraft[] {
  return [...(params || [])]
    .sort((a, b) => (a.sort_order ?? 0) - (b.sort_order ?? 0))
    .map((p) => {
      const opts = (p.options || []).map(optionToString).filter(Boolean)
      const ft: ParamFieldType =
        p.field_type === 'string' && opts.length > 0 ? 'select' : (p.field_type || 'string')
      return {
        uid: nextUid(),
        label: p.label || '',
        key: p.key || '',
        description: p.description || '',
        field_type: ft,
        required: Boolean(p.required),
        apply_stage: p.apply_stage || 'run',
        default_bool: Boolean(p.default_value),
        default_text:
          p.default_value === undefined || p.default_value === null
            ? ''
            : Array.isArray(p.default_value)
              ? p.default_value.join(', ')
              : String(p.default_value),
        options: opts,
        sort_order: p.sort_order ?? 0,
        clear_on_retry: Boolean(p.clear_on_retry),
      }
    })
}

export function draftsToParams(drafts: ParamRowDraft[]): { params?: FrameworkParamDef[]; error?: string } {
  const seen = new Set<string>()
  const out: FrameworkParamDef[] = []

  for (let i = 0; i < drafts.length; i += 1) {
    const row = drafts[i]
    const label = row.label.trim()
    const key = row.key.trim()
    if (!label && !key) continue
    if (!label) {
      return { error: `第 ${i + 1} 行参数缺少「参数名」` }
    }
    if (!PARAM_KEY_RE.test(key)) {
      return { error: `参数「${label}」的键名 "${key}" 格式不合法（支持如 -p、--job-start 或常规标识符）` }
    }
    if (seen.has(key)) {
      return { error: `存在重复的参数键：${key}` }
    }
    seen.add(key)

    const cleanOptions = row.options.map((s) => s.trim()).filter(Boolean)
    if ((row.field_type === 'select' || row.field_type === 'multi_select') && cleanOptions.length === 0) {
      return { error: `参数「${label} (${key})」为下拉/多选类型，请点击类型旁的 ... 配置可选项` }
    }

    let defaultVal: unknown = undefined
    if (row.field_type === 'boolean') {
      defaultVal = row.default_bool
    } else if (row.default_text.trim() !== '') {
      if (row.field_type === 'int') {
        const n = Number(row.default_text.trim())
        if (!Number.isFinite(n) || !Number.isInteger(n)) {
          return { error: `整数参数「${label}」的默认值必须为整数` }
        }
        defaultVal = n
      } else if (row.field_type === 'float') {
        const n = Number(row.default_text.trim())
        if (!Number.isFinite(n)) {
          return { error: `浮点参数「${label}」的默认值必须为有效数字` }
        }
        defaultVal = n
      } else if (row.field_type === 'multi_select') {
        defaultVal = row.default_text
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean)
      } else {
        defaultVal = row.default_text.trim()
      }
    }

    out.push({
      key,
      label,
      description: row.description.trim() || undefined,
      field_type: row.field_type,
      required: row.required,
      apply_stage: row.apply_stage || 'run',
      clear_on_retry: row.clear_on_retry,
      default_value: defaultVal,
      options: cleanOptions.length > 0 ? cleanOptions : undefined,
      sort_order: Number.isFinite(row.sort_order) ? Math.trunc(row.sort_order) : i + 1,
    })
  }

  return { params: out }
}

export function FrameworkParamsTable({
  rows,
  onChange,
}: {
  rows: ParamRowDraft[]
  onChange: (next: ParamRowDraft[]) => void
}) {
  const [optionsUid, setOptionsUid] = useState<string | null>(null)
  const [optionsDraftText, setOptionsDraftText] = useState('')

  const updateRow = (uid: string, patch: Partial<ParamRowDraft>) => {
    onChange(rows.map((r) => (r.uid === uid ? { ...r, ...patch } : r)))
  }

  const addRow = () => {
    const nextSort = rows.reduce((max, r) => Math.max(max, r.sort_order || 0), 0) + 1
    onChange([
      ...rows,
      {
        uid: nextUid(),
        label: '',
        key: '',
        description: '',
        field_type: 'string',
        required: false,
        apply_stage: 'run',
        default_text: '',
        default_bool: false,
        options: [],
        sort_order: nextSort,
        clear_on_retry: false,
      },
    ])
  }

  const removeRow = (uid: string) => {
    onChange(rows.filter((r) => r.uid !== uid))
  }

  const openOptionsDialog = (row: ParamRowDraft) => {
    setOptionsUid(row.uid)
    setOptionsDraftText(row.options.join('\n'))
  }

  const saveOptionsDialog = () => {
    if (!optionsUid) return
    const parsed = optionsDraftText
      .split(/[\n,]/)
      .map((s) => s.trim())
      .filter(Boolean)
    updateRow(optionsUid, { options: Array.from(new Set(parsed)) })
    setOptionsUid(null)
  }

  const activeOptionsRow = rows.find((r) => r.uid === optionsUid) || null

  return (
    <div className="space-y-3">
      <div className="flex items-center justify-between gap-2">
        <span className="inline-flex items-center gap-1.5 text-sm font-medium">
          参数清单（{rows.length}）
          <HelpTip content="维护框架支持的所有 CLI 参数（如 -p、--job-start、-k、-m）。运行时按适用阶段和排序自动拼装注入 {{cli_args}}（单行无占位符命令自动追加末尾），并同步写入 TESTX_CLI_ARGS 与 spec.json。" />
        </span>
        <Button type="button" size="sm" variant="outline" onClick={addRow}>
          <Plus className="mr-1 size-3.5" /> 新增参数
        </Button>
      </div>

      <div className="overflow-x-auto rounded-lg border">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead className="min-w-[115px]">参数名</TableHead>
              <TableHead className="min-w-[125px]">
                <span className="inline-flex items-center gap-1">
                  参数键
                  <HelpTip content="对应框架真实命令行标志（如 -p、-k、--job-start、--reruns），直接参与 {{cli_args}} 拼装。" />
                </span>
              </TableHead>
              <TableHead className="min-w-[150px]">描述</TableHead>
              <TableHead className="min-w-[138px]">类型</TableHead>
              <TableHead className="w-[54px] text-center">必填</TableHead>
              <TableHead className="min-w-[106px]">
                <span className="inline-flex items-center gap-1">
                  适用阶段
                  <HelpTip content="收集+执行：如 -k / -p / -m 会在 collect 和 run 同时传入；仅执行：如 --reruns / --job-start 仅在 run 阶段传入。" />
                </span>
              </TableHead>
              <TableHead className="min-w-[105px]">默认值</TableHead>
              <TableHead className="w-[68px]">排序</TableHead>
              <TableHead className="w-[82px] text-center">
                <span className="inline-flex items-center gap-1">
                  重跑清理
                  <HelpTip content="勾选后，失败用例免收集重跑时会自动清空该参数（如 -k / -p / -m），避免与选中用例冲突。" />
                </span>
              </TableHead>
              <TableHead className="w-[44px]" />
            </TableRow>
          </TableHeader>
          <TableBody>
            {rows.map((row) => {
              const needsOptions = row.field_type === 'select' || row.field_type === 'multi_select'
              return (
                <TableRow key={row.uid}>
                  <TableCell className="p-1.5">
                    <Input
                      value={row.label}
                      onChange={(e) => updateRow(row.uid, { label: e.target.value })}
                      placeholder="用例路径"
                      className="h-8 text-xs"
                    />
                  </TableCell>
                  <TableCell className="p-1.5">
                    <Input
                      value={row.key}
                      onChange={(e) => updateRow(row.uid, { key: e.target.value })}
                      placeholder="-p / --job-start"
                      className="h-8 font-mono text-xs"
                    />
                  </TableCell>
                  <TableCell className="p-1.5">
                    <Input
                      value={row.description}
                      onChange={(e) => updateRow(row.uid, { description: e.target.value })}
                      placeholder="说明（可选）"
                      className="h-8 text-xs"
                    />
                  </TableCell>
                  <TableCell className="p-1.5">
                    <div className="flex items-center gap-1">
                      <Select
                        value={row.field_type}
                        onValueChange={(v) => updateRow(row.uid, { field_type: v as ParamFieldType })}
                      >
                        <SelectTrigger className="h-8 text-xs">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="string">字符串</SelectItem>
                          <SelectItem value="int">整数</SelectItem>
                          <SelectItem value="float">浮点数</SelectItem>
                          <SelectItem value="boolean">布尔值</SelectItem>
                          <SelectItem value="select">下拉单选</SelectItem>
                          <SelectItem value="multi_select">多选</SelectItem>
                        </SelectContent>
                      </Select>
                      {needsOptions && (
                        <Button
                          type="button"
                          size="icon"
                          variant={row.options.length > 0 ? 'secondary' : 'outline'}
                          className="relative size-8 shrink-0"
                          title={row.options.length > 0 ? `配置可选项（已配 ${row.options.length} 项）` : '配置可选项'}
                          aria-label={`配置${row.label || row.key || '参数'}可选项`}
                          onClick={() => openOptionsDialog(row)}
                        >
                          <MoreHorizontal className="size-3.5" />
                          {row.options.length > 0 && (
                            <span className="absolute -top-1 -right-1 flex h-4 min-w-4 items-center justify-center rounded-full bg-primary px-1 text-[9px] text-primary-foreground">
                              {row.options.length}
                            </span>
                          )}
                        </Button>
                      )}
                    </div>
                  </TableCell>
                  <TableCell className="p-1.5 text-center">
                    <div className="flex justify-center">
                      <Checkbox
                        checked={row.required}
                        onCheckedChange={(v) => updateRow(row.uid, { required: Boolean(v) })}
                        aria-label={`必填 ${row.key}`}
                      />
                    </div>
                  </TableCell>
                  <TableCell className="p-1.5">
                    <Select
                      value={row.apply_stage}
                      onValueChange={(v) => updateRow(row.uid, { apply_stage: v as ParamApplyStage })}
                    >
                      <SelectTrigger className="h-8 text-xs">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="run">仅执行</SelectItem>
                        <SelectItem value="collect">仅收集</SelectItem>
                        <SelectItem value="both">收集+执行</SelectItem>
                      </SelectContent>
                    </Select>
                  </TableCell>
                  <TableCell className="p-1.5">
                    {row.field_type === 'boolean' ? (
                      <div className="flex h-8 items-center justify-center">
                        <Checkbox
                          checked={row.default_bool}
                          onCheckedChange={(v) => updateRow(row.uid, { default_bool: Boolean(v) })}
                          aria-label={`默认勾选 ${row.key}`}
                        />
                      </div>
                    ) : row.field_type === 'select' && row.options.length > 0 ? (
                      <Select
                        value={row.default_text || '__none__'}
                        onValueChange={(v) => updateRow(row.uid, { default_text: v === '__none__' ? '' : v })}
                      >
                        <SelectTrigger className="h-8 text-xs">
                          <SelectValue placeholder="无" />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="__none__">无默认</SelectItem>
                          {row.options.map((opt) => (
                            <SelectItem key={opt} value={opt}>
                              {opt}
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                    ) : (
                      <Input
                        type={row.field_type === 'int' || row.field_type === 'float' ? 'number' : 'text'}
                        step={row.field_type === 'float' ? 'any' : 1}
                        value={row.default_text}
                        onChange={(e) => updateRow(row.uid, { default_text: e.target.value })}
                        placeholder={row.field_type === 'multi_select' ? '逗号分隔' : '可选'}
                        className="h-8 font-mono text-xs"
                      />
                    )}
                  </TableCell>
                  <TableCell className="p-1.5">
                    <Input
                      type="number"
                      value={row.sort_order}
                      onChange={(e) => updateRow(row.uid, { sort_order: Number(e.target.value) || 0 })}
                      className="h-8 text-center text-xs tabular-nums"
                    />
                  </TableCell>
                  <TableCell className="p-1.5 text-center">
                    <div className="flex justify-center">
                      <Checkbox
                        checked={row.clear_on_retry}
                        onCheckedChange={(v) => updateRow(row.uid, { clear_on_retry: Boolean(v) })}
                        aria-label={`重跑自动清理 ${row.key}`}
                      />
                    </div>
                  </TableCell>
                  <TableCell className="p-1.5 text-right">
                    <Button
                      type="button"
                      size="icon"
                      variant="ghost"
                      className="size-8 text-muted-foreground hover:text-destructive"
                      title="删除参数"
                      onClick={() => removeRow(row.uid)}
                    >
                      <Trash2 className="size-3.5" />
                    </Button>
                  </TableCell>
                </TableRow>
              )
            })}
            {rows.length === 0 && (
              <TableRow>
                <TableCell colSpan={10} className="py-8 text-center text-xs text-muted-foreground">
                  暂无框架参数，点击右上角「新增参数」或载入 MarkRunner / Pytest 预设
                </TableCell>
              </TableRow>
            )}
          </TableBody>
        </Table>
      </div>

      {/* 下拉/多选参数候选项弹窗 */}
      <Dialog open={Boolean(optionsUid)} onOpenChange={(o) => !o && setOptionsUid(null)}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle className="flex items-center gap-1.5">
              可选项 · {activeOptionsRow?.label || activeOptionsRow?.key || '参数'}
              <HelpTip content="每行输入一个选项值（也支持英文逗号分隔），供下拉单选或多选参数使用。" />
            </DialogTitle>
          </DialogHeader>
          <Textarea
            rows={5}
            value={optionsDraftText}
            onChange={(e) => setOptionsDraftText(e.target.value)}
            placeholder={'passed-only\nfailed-only\nall'}
            className="font-mono text-xs"
          />
          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => setOptionsUid(null)}>
              取消
            </Button>
            <Button type="button" onClick={saveOptionsDialog}>
              确定
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
