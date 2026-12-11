import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Pencil, Plus, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import { useAuth } from '@/app/auth'
import type { Framework, FrameworkParamDef, ParamFieldType } from '@/lib/types'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { Badge } from '@/components/ui/badge'
import { Textarea } from '@/components/ui/textarea'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Sheet, SheetContent, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { HelpTip } from '@/shared/help-tip'

const FIELD_TYPE_LABELS: Record<ParamFieldType, string> = {
  string: '字符串',
  int: '整数',
  float: '浮点数',
  boolean: '布尔值',
  multi_select: '多选',
}

const PARAM_KEY_RE = /^[A-Za-z_][A-Za-z0-9_-]*$/

function formatDefault(val: unknown): string {
  if (val === undefined || val === null || val === '') return '-'
  if (Array.isArray(val)) return val.join(', ')
  if (typeof val === 'boolean') return val ? 'true' : 'false'
  return String(val)
}

export function FrameworkParamsDrawer({
  framework,
  onClose,
}: {
  framework: Framework | null
  onClose: () => void
}) {
  const qc = useQueryClient()
  const { can } = useAuth()
  const canAdd = can('post/api/v1/frameworks/{name}/params')
  const canEdit = can('put/api/v1/frameworks/{name}/params/{key}')
  const canDelete = can('delete/api/v1/frameworks/{name}/params/{key}')

  const { data: frameworks = [] } = useQuery({ queryKey: ['frameworks'], queryFn: api.listFrameworks })
  const current = frameworks.find((f) => f.name === framework?.name) || framework
  const params = current?.params || []

  const [dialogOpen, setDialogOpen] = useState(false)
  const [editing, setEditing] = useState<FrameworkParamDef | null>(null)
  const [key, setKey] = useState('')
  const [label, setLabel] = useState('')
  const [fieldType, setFieldType] = useState<ParamFieldType>('string')
  const [required, setRequired] = useState(false)
  const [sortOrder, setSortOrder] = useState(0)
  const [defaultText, setDefaultText] = useState('')
  const [defaultBool, setDefaultBool] = useState(false)
  const [optionsText, setOptionsText] = useState('[]')
  const [description, setDescription] = useState('')

  const openEditor = (p: FrameworkParamDef | null) => {
    setEditing(p)
    if (p) {
      setKey(p.key)
      setLabel(p.label)
      setFieldType(p.field_type || 'string')
      setRequired(Boolean(p.required))
      setSortOrder(p.sort_order ?? 0)
      setDefaultBool(Boolean(p.default_value))
      setDefaultText(
        p.default_value === undefined || p.default_value === null
          ? ''
          : Array.isArray(p.default_value)
            ? p.default_value.join(',')
            : String(p.default_value),
      )
      setOptionsText(JSON.stringify(p.options || [], null, 2))
      setDescription(p.description || '')
    } else {
      setKey('')
      setLabel('')
      setFieldType('string')
      setRequired(false)
      setSortOrder(params.length + 1)
      setDefaultBool(false)
      setDefaultText('')
      setOptionsText('[]')
      setDescription('')
    }
    setDialogOpen(true)
  }

  const saveMutation = useMutation({
    mutationFn: async () => {
      if (!current) return
      const cleanKey = key.trim()
      if (!PARAM_KEY_RE.test(cleanKey)) {
        throw new Error('参数名需以字母或下划线开头，仅含字母/数字/下划线/连字符')
      }
      if (!label.trim()) {
        throw new Error('请输入显示名称')
      }
      let options: FrameworkParamDef['options'] = []
      try {
        const parsed = JSON.parse(optionsText.trim() || '[]')
        if (!Array.isArray(parsed)) throw new Error('not array')
        options = parsed
      } catch {
        throw new Error('可选项须为合法 JSON 数组，例如 ["smoke", "regression"]')
      }
      if (fieldType === 'multi_select' && options.length === 0) {
        throw new Error('多选参数必须配置可选项')
      }

      let defaultVal: unknown = undefined
      if (fieldType === 'boolean') {
        defaultVal = defaultBool
      } else if (defaultText.trim() !== '') {
        if (fieldType === 'int') {
          const n = Number(defaultText.trim())
          if (!Number.isInteger(n)) throw new Error('整数参数默认值必须为整数')
          defaultVal = n
        } else if (fieldType === 'float') {
          const n = Number(defaultText.trim())
          if (!Number.isFinite(n)) throw new Error('浮点参数默认值必须为有效数字')
          defaultVal = n
        } else if (fieldType === 'multi_select') {
          defaultVal = defaultText
            .split(',')
            .map((s) => s.trim())
            .filter(Boolean)
        } else {
          defaultVal = defaultText
        }
      }

      const payload: FrameworkParamDef = {
        key: cleanKey,
        label: label.trim(),
        field_type: fieldType,
        required,
        sort_order: Number(sortOrder) || 0,
        default_value: defaultVal,
        options: options.length > 0 ? options : undefined,
        description: description.trim() || undefined,
      }
      return editing
        ? api.updateFrameworkParam(current.name, editing.key, payload)
        : api.createFrameworkParam(current.name, payload)
    },
    onSuccess: () => {
      toast.success(editing ? '参数已更新' : '参数已新增')
      setDialogOpen(false)
      void qc.invalidateQueries({ queryKey: ['frameworks'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteMutation = useMutation({
    mutationFn: (paramKey: string) => api.deleteFrameworkParam(current!.name, paramKey),
    onSuccess: () => {
      toast.success('参数已删除')
      void qc.invalidateQueries({ queryKey: ['frameworks'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  return (
    <>
      <Sheet open={Boolean(framework)} onOpenChange={(o) => !o && onClose()}>
        <SheetContent className="flex w-full flex-col sm:max-w-3xl">
          <SheetHeader>
            <SheetTitle className="flex items-center gap-1.5">
              {current?.display_name} · 参数配置
              <HelpTip content="此处维护的参数元数据会自动驱动「创建测试任务」与「执行模板」中的动态参数表单，并随 TESTX_SPEC_FILE / {{params.*}} 传递给测试框架。" />
            </SheetTitle>
          </SheetHeader>

          <div className="flex flex-1 flex-col gap-3 overflow-y-auto px-4 pb-4">
            <div className="flex justify-end">
              {canAdd && (
                <Button size="sm" onClick={() => openEditor(null)}>
                  <Plus className="mr-1.5 size-4" /> 新增参数
                </Button>
              )}
            </div>

            <div className="rounded-lg border">
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>参数名</TableHead>
                    <TableHead>显示名称</TableHead>
                    <TableHead>类型</TableHead>
                    <TableHead>必填</TableHead>
                    <TableHead>默认值</TableHead>
                    <TableHead>排序</TableHead>
                    <TableHead className="text-right">操作</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {params.map((p) => (
                    <TableRow key={p.key}>
                      <TableCell className="font-mono text-xs">{p.key}</TableCell>
                      <TableCell>
                        <div className="flex items-center gap-1 text-sm font-medium">
                          {p.label}
                          {p.description && <HelpTip content={p.description} />}
                        </div>
                      </TableCell>
                      <TableCell>
                        <Badge variant="secondary" className="text-xs">
                          {FIELD_TYPE_LABELS[p.field_type] || p.field_type}
                        </Badge>
                      </TableCell>
                      <TableCell className="text-xs">{p.required ? '是' : '否'}</TableCell>
                      <TableCell className="max-w-32 truncate font-mono text-xs text-muted-foreground">
                        {formatDefault(p.default_value)}
                      </TableCell>
                      <TableCell className="tabular-nums text-xs text-muted-foreground">{p.sort_order ?? 0}</TableCell>
                      <TableCell className="text-right">
                        <div className="flex items-center justify-end gap-1">
                          {canEdit && (
                            <Button size="icon" variant="ghost" title="编辑参数" onClick={() => openEditor(p)}>
                              <Pencil className="size-4" />
                            </Button>
                          )}
                          {canDelete && (
                            <Button
                              size="icon"
                              variant="ghost"
                              className="text-destructive hover:text-destructive"
                              title="删除参数"
                              onClick={() => deleteMutation.mutate(p.key)}
                            >
                              <Trash2 className="size-4" />
                            </Button>
                          )}
                        </div>
                      </TableCell>
                    </TableRow>
                  ))}
                  {params.length === 0 && (
                    <TableRow>
                      <TableCell colSpan={7} className="py-10 text-center text-sm text-muted-foreground">
                        暂无参数定义，点击右上角「新增参数」配置
                      </TableCell>
                    </TableRow>
                  )}
                </TableBody>
              </Table>
            </div>
          </div>
        </SheetContent>
      </Sheet>

      <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
        <DialogContent className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>{editing ? `编辑参数 · ${editing.key}` : '新增框架参数'}</DialogTitle>
          </DialogHeader>
          <div className="space-y-3 py-2">
            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>参数名 (key)</Label>
                <Input
                  value={key}
                  disabled={Boolean(editing)}
                  onChange={(e) => setKey(e.target.value)}
                  placeholder="如：tags"
                  className="font-mono text-xs"
                />
              </div>
              <div className="space-y-1.5">
                <Label>显示名称</Label>
                <Input value={label} onChange={(e) => setLabel(e.target.value)} placeholder="如：用例标签" />
              </div>
            </div>

            <div className="grid grid-cols-3 gap-3">
              <div className="space-y-1.5">
                <Label>参数类型</Label>
                <Select value={fieldType} onValueChange={(v) => setFieldType(v as ParamFieldType)}>
                  <SelectTrigger>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="string">字符串</SelectItem>
                    <SelectItem value="int">整数</SelectItem>
                    <SelectItem value="float">浮点数</SelectItem>
                    <SelectItem value="boolean">布尔值</SelectItem>
                    <SelectItem value="multi_select">多选</SelectItem>
                  </SelectContent>
                </Select>
              </div>
              <div className="space-y-1.5">
                <Label>排序</Label>
                <Input
                  type="number"
                  value={sortOrder}
                  onChange={(e) => setSortOrder(Number(e.target.value) || 0)}
                />
              </div>
              <div className="flex items-end justify-between rounded-md border px-3 py-2">
                <Label className="text-xs">必填</Label>
                <Switch checked={required} onCheckedChange={setRequired} />
              </div>
            </div>

            <div className="space-y-1.5">
              <Label>{fieldType === 'multi_select' ? '默认值（英文逗号分隔）' : '默认值'}</Label>
              {fieldType === 'boolean' ? (
                <div className="flex items-center justify-between rounded-md border px-3 py-2">
                  <span className="text-xs text-muted-foreground">默认开启</span>
                  <Switch checked={defaultBool} onCheckedChange={setDefaultBool} />
                </div>
              ) : (
                <Input
                  type={fieldType === 'int' || fieldType === 'float' ? 'number' : 'text'}
                  step={fieldType === 'float' ? 'any' : 1}
                  value={defaultText}
                  onChange={(e) => setDefaultText(e.target.value)}
                  placeholder="可选默认值"
                />
              )}
            </div>

            <div className="space-y-1.5">
              <Label className="inline-flex items-center gap-1">
                可选项 (JSON)
                <HelpTip content='字符串/整数等类型填写可选项后会渲染为下拉选择框；多选类型必填，格式如 ["smoke","regression"] 或 [{"label":"冒烟","value":"smoke"}]。' />
              </Label>
              <Textarea
                rows={2}
                value={optionsText}
                onChange={(e) => setOptionsText(e.target.value)}
                className="font-mono text-xs"
                placeholder='["smoke", "regression"]'
              />
            </div>

            <div className="space-y-1.5">
              <Label>参数说明（可选，展示在表单 ? 提示中）</Label>
              <Input value={description} onChange={(e) => setDescription(e.target.value)} />
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setDialogOpen(false)}>
              取消
            </Button>
            <Button onClick={() => saveMutation.mutate()} disabled={saveMutation.isPending}>
              保存参数
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  )
}
