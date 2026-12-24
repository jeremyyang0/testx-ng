import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react'
import { ChevronLeft, ChevronRight, Info, LoaderCircle, Plus, RefreshCw, Save, Search, Trash2, Upload, X, Zap } from 'lucide-react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Field, FieldDescription, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Switch } from '@/components/ui/switch'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Textarea } from '@/components/ui/textarea'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { aiApi } from '@/features/ai/api'
import { ALL_THINKING_LEVELS, PERMISSION_MODE_META, THINKING_LEVEL_META } from '@/features/ai/thinking'
import type {
  AiModelRecord,
  McpServerRecord,
  PermissionMode,
  SkillRecord,
  UsageSummary,
  WorkspaceAgentConfig,
} from '@/features/ai/types'
import { SwitchField } from './model-card'

const THINKING_OPTIONS = ALL_THINKING_LEVELS.map((value) => ({
  value,
  label: THINKING_LEVEL_META[value].menuLabel,
}))

export function AgentSection({
  config,
  models,
  onSaved,
}: {
  config: WorkspaceAgentConfig | undefined
  models: AiModelRecord[]
  onSaved: () => void
}) {
  const [form, setForm] = useState<WorkspaceAgentConfig | null>(null)
  const [saving, setSaving] = useState(false)

  useEffect(() => {
    if (config && !form) setForm(config)
  }, [config, form])

  if (!form) {
    return <p className="text-sm text-muted-foreground">正在加载 Agent 配置…</p>
  }

  const chatModels = models.filter((m) => m.model_type === 'chat' && m.is_enabled)

  const handleSave = async (event: FormEvent) => {
    event.preventDefault()
    setSaving(true)
    try {
      await aiApi.saveAgentConfig(form)
      toast.success('Agent 配置已保存，新会话将使用新配置')
      onSaved()
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setSaving(false)
    }
  }

  return (
    <form onSubmit={handleSave} className="flex flex-col gap-6">
      <Card>
        <CardContent className="flex flex-col gap-5 pt-1">
          <FieldGroup className="form-grid">
            <Field>
              <FieldLabel>助手名称</FieldLabel>
              <Input
                value={form.name}
                onChange={(e) => setForm({ ...form, name: e.target.value })}
                placeholder="小测"
              />
            </Field>
            <Field>
              <FieldLabel>默认对话模型</FieldLabel>
              <Select
                value={form.default_model_id || '__auto__'}
                onValueChange={(v) => setForm({ ...form, default_model_id: v === '__auto__' ? null : v })}
              >
                <SelectTrigger className="w-full">
                  <SelectValue placeholder="跟随模型服务中的默认模型" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__auto__">自动选择默认对话模型</SelectItem>
                  {chatModels.map((m) => (
                    <SelectItem key={m.id} value={m.id}>
                      {m.name} ({m.model_id})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
            <Field>
              <FieldLabel>默认思考强度</FieldLabel>
              <Select
                value={form.thinking_level || 'medium'}
                onValueChange={(v) => setForm({ ...form, thinking_level: v })}
              >
                <SelectTrigger className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {THINKING_OPTIONS.map((opt) => (
                    <SelectItem key={opt.value} value={opt.value}>
                      {opt.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
            <Field>
              <FieldLabel>默认 Agent 权限模式</FieldLabel>
              <Select
                value={form.default_permission_mode || 'request_review'}
                onValueChange={(v) =>
                  setForm({ ...form, default_permission_mode: v as PermissionMode })
                }
              >
                <SelectTrigger className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {(['request_review', 'bypass'] as PermissionMode[]).map((mode) => (
                    <SelectItem key={mode} value={mode}>
                      {PERMISSION_MODE_META[mode].label} · {PERMISSION_MODE_META[mode].badge}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <FieldDescription>
                {PERMISSION_MODE_META[form.default_permission_mode || 'request_review'].description}
              </FieldDescription>
            </Field>
            <Field>
              <FieldLabel>单轮最大工具调用次数</FieldLabel>
              <Input
                type="number"
                min={1}
                max={500}
                value={form.max_tool_turns}
                onChange={(e) => setForm({ ...form, max_tool_turns: Number(e.target.value) })}
              />
            </Field>
            <Field>
              <FieldLabel>工具调用超时（秒）</FieldLabel>
              <Input
                type="number"
                min={10}
                max={3600}
                value={form.tool_timeout_secs}
                onChange={(e) => setForm({ ...form, tool_timeout_secs: Number(e.target.value) })}
              />
            </Field>
            <Field>
              <FieldLabel>远程 MCP 域名白名单（逗号分隔，留空不限制）</FieldLabel>
              <Input
                className="font-mono text-xs"
                placeholder="例如 mcp.internal.company.com, 10.0.0.5"
                value={(form.mcp_allowed_hosts || []).join(', ')}
                onChange={(e) =>
                  setForm({
                    ...form,
                    mcp_allowed_hosts: e.target.value
                      .split(',')
                      .map((s) => s.trim())
                      .filter(Boolean),
                  })
                }
              />
            </Field>
          </FieldGroup>

          <Field>
            <FieldLabel>附加系统提示词</FieldLabel>
            <Textarea
              rows={5}
              placeholder="补充团队自定义测试规范、告警口径或输出格式要求…"
              value={form.system_prompt}
              onChange={(e) => setForm({ ...form, system_prompt: e.target.value })}
            />
            <FieldDescription>
              追加在平台内置业务规范与安全策略之后，仅影响之后新建或继续的对话。
            </FieldDescription>
          </Field>

          <FieldGroup className="form-grid ai-capability-grid">
            <SwitchField
              label="允许用户创建个人技能"
              checked={form.allow_user_skills}
              onChange={(v) => setForm({ ...form, allow_user_skills: v })}
              hint="用户可在工作台内上传或编写仅自己可见的 Markdown 技能"
            />
            <SwitchField
              label="允许用户配置个人 MCP"
              checked={form.allow_user_mcp}
              onChange={(v) => setForm({ ...form, allow_user_mcp: v })}
              hint="用户可在工作台内接入符合白名单策略的远程 HTTP MCP"
            />
          </FieldGroup>

          <div className="flex justify-end border-t pt-4">
            <Button type="submit" disabled={saving}>
              {saving ? <LoaderCircle className="animate-spin" data-icon="inline-start" /> : <Save data-icon="inline-start" />}
              保存 Agent 配置
            </Button>
          </div>
        </CardContent>
      </Card>
    </form>
  )
}

export function SkillsSection({
  skills,
  editorOpen,
  onEditorOpenChange,
  onChanged,
}: {
  skills: SkillRecord[]
  editorOpen: boolean
  onEditorOpenChange: (open: boolean) => void
  onChanged: () => void
}) {
  const fileRef = useRef<HTMLInputElement>(null)
  const [name, setName] = useState('')
  const [slug, setSlug] = useState('')
  const [description, setDescription] = useState('')
  const [content, setContent] = useState('')
  const [pending, setPending] = useState(false)

  const handleCreate = async (e: FormEvent) => {
    e.preventDefault()
    if (!name.trim() || !content.trim()) {
      toast.error('请填写技能名称与 Markdown 正文')
      return
    }
    setPending(true)
    try {
      await aiApi.createGlobalSkill({
        name: name.trim(),
        slug: slug.trim() || undefined,
        description: description.trim(),
        content,
        is_enabled: true,
      })
      toast.success('共享技能已保存')
      setName('')
      setSlug('')
      setDescription('')
      setContent('')
      onEditorOpenChange(false)
      onChanged()
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setPending(false)
    }
  }

  const handleUploadZip = async (file: File | undefined) => {
    if (!file) return
    setPending(true)
    try {
      await aiApi.uploadGlobalSkillZip(file)
      toast.success('技能 ZIP 包已导入')
      onEditorOpenChange(false)
      onChanged()
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setPending(false)
      if (fileRef.current) fileRef.current.value = ''
    }
  }

  return (
    <div className="flex flex-col gap-4 pb-16">
      <div className="table-scroll">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>名称</TableHead>
              <TableHead>调用指令</TableHead>
              <TableHead>说明</TableHead>
              <TableHead className="w-20">启用</TableHead>
              <TableHead className="w-20">操作</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {skills.length === 0 ? (
              <TableRow>
                <TableCell colSpan={5} className="py-10 text-center text-muted-foreground">
                  暂无共享技能
                </TableCell>
              </TableRow>
            ) : (
              skills.map((s) => (
                <TableRow key={s.id}>
                  <TableCell>
                    <span className="flex items-center gap-2 font-medium">
                      <span>{s.name}</span>
                      {s.is_builtin && <Badge variant="secondary">内置</Badge>}
                    </span>
                  </TableCell>
                  <TableCell className="font-mono text-xs text-muted-foreground">/{s.slug}</TableCell>
                  <TableCell>
                    <span className="table-text" title={s.description}>
                      {s.description || '-'}
                    </span>
                  </TableCell>
                  <TableCell>
                    <Switch
                      checked={s.is_enabled}
                      onCheckedChange={async (v) => {
                        try {
                          await aiApi.updateGlobalSkill(s.id, { is_enabled: v })
                          onChanged()
                        } catch (err) {
                          toast.error((err as Error).message)
                        }
                      }}
                    />
                  </TableCell>
                  <TableCell>
                    <Button
                      size="icon-sm"
                      variant="ghost"
                      disabled={s.is_builtin}
                      title={s.is_builtin ? '内置技能不可删除' : '删除技能'}
                      onClick={async () => {
                        try {
                          await aiApi.deleteGlobalSkill(s.id)
                          toast.success('技能已删除')
                          onChanged()
                        } catch (err) {
                          toast.error((err as Error).message)
                        }
                      }}
                    >
                      <Trash2 className="size-4" />
                    </Button>
                  </TableCell>
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </div>

      <Sheet open={editorOpen} onOpenChange={onEditorOpenChange}>
        <SheetContent className="editor-sheet sm:max-w-2xl p-0">
          <SheetHeader className="border-b px-6 py-4">
            <SheetTitle>新增共享技能</SheetTitle>
            <SheetDescription className="sr-only">新增平台共享技能</SheetDescription>
          </SheetHeader>
          <div className="editor-body">
            <form onSubmit={handleCreate} className="flex flex-col gap-5">
              <div className="flex items-center justify-between gap-3 rounded-lg border bg-muted/40 px-4 py-3">
                <div className="text-xs text-muted-foreground">
                  支持直接导入含 <code className="font-mono">SKILL.md</code> 与 <code className="font-mono">references/*.md</code> 的 ZIP 技能包，或在下方直接编写。
                </div>
                <input
                  ref={fileRef}
                  type="file"
                  accept=".zip,application/zip"
                  className="hidden"
                  onChange={(e) => void handleUploadZip(e.target.files?.[0])}
                />
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={pending}
                  onClick={() => fileRef.current?.click()}
                >
                  <Upload data-icon="inline-start" />
                  导入 ZIP
                </Button>
              </div>

              <FieldGroup className="form-grid">
                <Field>
                  <FieldLabel>技能名称</FieldLabel>
                  <Input
                    required
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    placeholder="例如：移动端兼容性排障规范"
                  />
                </Field>
                <Field>
                  <FieldLabel>Slug 标识（可选）</FieldLabel>
                  <Input
                    className="font-mono text-xs"
                    value={slug}
                    onChange={(e) => setSlug(e.target.value)}
                    placeholder="如 mobile-compat-guide"
                  />
                </Field>
              </FieldGroup>

              <Field>
                <FieldLabel>简短说明</FieldLabel>
                <Input
                  value={description}
                  onChange={(e) => setDescription(e.target.value)}
                  placeholder="说明该技能的适用场景与触发时机"
                />
              </Field>

              <Field>
                <FieldLabel>SKILL.md 规范正文</FieldLabel>
                <Textarea
                  required
                  rows={10}
                  className="font-mono text-xs"
                  value={content}
                  onChange={(e) => setContent(e.target.value)}
                  placeholder="# 技能标题&#10;&#10;## 步骤与检查点&#10;1. ..."
                />
              </Field>

              <div className="form-actions">
                <Button type="button" variant="outline" onClick={() => onEditorOpenChange(false)}>
                  取消
                </Button>
                <Button type="submit" disabled={pending}>
                  {pending && <LoaderCircle className="animate-spin" data-icon="inline-start" />}
                  保存技能
                </Button>
              </div>
            </form>
          </div>
        </SheetContent>
      </Sheet>
    </div>
  )
}

export function McpSection({
  servers,
  editorOpen,
  onEditorOpenChange,
  onChanged,
}: {
  servers: McpServerRecord[]
  editorOpen: boolean
  onEditorOpenChange: (open: boolean) => void
  onChanged: () => void
}) {
  const [name, setName] = useState('')
  const [description, setDescription] = useState('')
  const [url, setUrl] = useState('')
  const [headersRaw, setHeadersRaw] = useState('')
  const [timeoutSecs, setTimeoutSecs] = useState(30)
  const [pending, setPending] = useState(false)
  const [probingId, setProbingId] = useState<string | null>(null)
  const [draftProbeTools, setDraftProbeTools] = useState<Array<{ name: string; description: string }> | null>(null)

  const parseHeaders = () => {
    const headers: Record<string, string> = {}
    for (const line of headersRaw.split('\n')) {
      const idx = line.indexOf('=')
      if (idx > 0) headers[line.slice(0, idx).trim()] = line.slice(idx + 1).trim()
    }
    return headers
  }

  const handleProbeDraft = async () => {
    if (!url.trim()) {
      toast.error('请填写服务地址')
      return
    }
    setProbingId('draft')
    setDraftProbeTools(null)
    try {
      const res = await aiApi.probeGlobalMcpDraft({ name: name.trim(), url: url.trim(), headers: parseHeaders() })
      if (res.ok) {
        setDraftProbeTools(res.tools)
        toast.success(`探测成功，发现 ${res.tools.length} 个工具`)
      } else {
        toast.error(res.message)
      }
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setProbingId(null)
    }
  }

  const handleSave = async (e: FormEvent) => {
    e.preventDefault()
    if (!name.trim() || !url.trim()) {
      toast.error('请填写名称和服务地址')
      return
    }
    setPending(true)
    try {
      await aiApi.createGlobalMcp({
        name: name.trim(),
        description: description.trim(),
        url: url.trim(),
        headers: parseHeaders(),
        timeout_secs: timeoutSecs,
      })
      toast.success('共享 HTTP MCP 已保存')
      setName('')
      setDescription('')
      setUrl('')
      setHeadersRaw('')
      setDraftProbeTools(null)
      onEditorOpenChange(false)
      onChanged()
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setPending(false)
    }
  }

  return (
    <div className="flex flex-col gap-4 pb-16">
      <div className="table-scroll">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>名称</TableHead>
              <TableHead>服务地址</TableHead>
              <TableHead>凭据头</TableHead>
              <TableHead className="w-24">状态</TableHead>
              <TableHead className="w-28">操作</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {servers.length === 0 ? (
              <TableRow>
                <TableCell colSpan={5} className="py-10 text-center text-muted-foreground">
                  暂无共享 MCP 服务，点击右上角“新增 MCP”接入远程 Streamable HTTP 工具
                </TableCell>
              </TableRow>
            ) : (
              servers.map((m) => (
                <TableRow key={m.id}>
                  <TableCell>
                    <div className="font-medium">{m.name}</div>
                    {m.description && (
                      <div className="text-xs text-muted-foreground">{m.description}</div>
                    )}
                  </TableCell>
                  <TableCell>
                    <span className="table-text font-mono text-xs" title={m.url}>
                      {m.url}
                    </span>
                  </TableCell>
                  <TableCell className="text-xs text-muted-foreground">
                    {m.header_keys?.length ? m.header_keys.join('、') : '-'}
                  </TableCell>
                  <TableCell>
                    <Badge variant={m.is_enabled ? 'secondary' : 'outline'}>
                      {m.is_enabled ? '启用' : '停用'}
                    </Badge>
                  </TableCell>
                  <TableCell>
                    <div className="flex items-center gap-1">
                      <Button
                        size="icon-sm"
                        variant="ghost"
                        title="连通性探测"
                        disabled={probingId === m.id}
                        onClick={async () => {
                          setProbingId(m.id)
                          try {
                            const r = await aiApi.probeGlobalMcpSaved(m.id)
                            if (r.ok) toast.success(`${m.name} 探测成功，发现 ${r.tools.length} 个工具`)
                            else toast.error(r.message)
                          } catch (err) {
                            toast.error((err as Error).message)
                          } finally {
                            setProbingId(null)
                          }
                        }}
                      >
                        {probingId === m.id ? (
                          <LoaderCircle className="size-4 animate-spin" />
                        ) : (
                          <Zap className="size-4" />
                        )}
                      </Button>
                      <Button
                        size="icon-sm"
                        variant="ghost"
                        title="删除"
                        onClick={async () => {
                          try {
                            await aiApi.deleteGlobalMcp(m.id)
                            toast.success('MCP 已删除')
                            onChanged()
                          } catch (err) {
                            toast.error((err as Error).message)
                          }
                        }}
                      >
                        <Trash2 className="size-4" />
                      </Button>
                    </div>
                  </TableCell>
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </div>

      <Sheet open={editorOpen} onOpenChange={onEditorOpenChange}>
        <SheetContent className="editor-sheet sm:max-w-2xl p-0">
          <SheetHeader className="border-b px-6 py-4">
            <SheetTitle>新增远程 HTTP MCP</SheetTitle>
            <SheetDescription className="sr-only">新增远程 Streamable HTTP MCP 服务</SheetDescription>
          </SheetHeader>
          <div className="editor-body">
            <form onSubmit={handleSave} className="flex flex-col gap-5">
              <FieldGroup className="form-grid">
                <Field>
                  <FieldLabel>名称</FieldLabel>
                  <Input
                    required
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    placeholder="如 jira-tools"
                  />
                </Field>
                <Field>
                  <FieldLabel>超时（秒）</FieldLabel>
                  <Input
                    type="number"
                    min={5}
                    max={3600}
                    value={timeoutSecs}
                    onChange={(e) => setTimeoutSecs(Number(e.target.value))}
                  />
                </Field>
                <Field className="sm:col-span-2">
                  <FieldLabel>说明</FieldLabel>
                  <Input
                    value={description}
                    onChange={(e) => setDescription(e.target.value)}
                    placeholder="简要说明该 MCP 提供的工具能力"
                  />
                </Field>
                <Field className="sm:col-span-2">
                  <FieldLabel>Streamable HTTP 服务地址</FieldLabel>
                  <Input
                    required
                    type="url"
                    className="font-mono text-xs"
                    value={url}
                    onChange={(e) => setUrl(e.target.value)}
                    placeholder="https://mcp.example.com/mcp"
                  />
                </Field>
                <Field className="sm:col-span-2">
                  <FieldLabel>请求头凭据（KEY=VALUE，每行一个，只写不读）</FieldLabel>
                  <Textarea
                    rows={3}
                    className="font-mono text-xs"
                    value={headersRaw}
                    onChange={(e) => setHeadersRaw(e.target.value)}
                    placeholder="Authorization=Bearer xxx"
                  />
                </Field>
              </FieldGroup>

              {draftProbeTools && (
                <div className="rounded-lg border bg-muted/40 p-3 text-xs">
                  <div className="mb-1.5 font-medium">发现 {draftProbeTools.length} 个工具</div>
                  <div className="flex flex-wrap gap-1.5">
                    {draftProbeTools.map((t) => (
                      <Badge key={t.name} variant="outline" className="font-mono">
                        {t.name}
                      </Badge>
                    ))}
                  </div>
                </div>
              )}

              <div className="form-actions">
                <Button
                  type="button"
                  variant="outline"
                  className="mr-auto"
                  disabled={probingId === 'draft'}
                  onClick={() => void handleProbeDraft()}
                >
                  {probingId === 'draft' ? (
                    <LoaderCircle className="animate-spin" data-icon="inline-start" />
                  ) : (
                    <Zap data-icon="inline-start" />
                  )}
                  探测工具列表
                </Button>
                <Button type="button" variant="outline" onClick={() => onEditorOpenChange(false)}>
                  取消
                </Button>
                <Button type="submit" disabled={pending}>
                  {pending && <LoaderCircle className="animate-spin" data-icon="inline-start" />}
                  保存 MCP
                </Button>
              </div>
            </form>
          </div>
        </SheetContent>
      </Sheet>
    </div>
  )
}

const USAGE_DAY_OPTIONS = [
  { value: '1', label: '近 24 小时' },
  { value: '7', label: '近 7 天' },
  { value: '14', label: '近 14 天' },
  { value: '30', label: '近 30 天' },
  { value: '90', label: '近 90 天' },
] as const

const USAGE_PAGE_SIZES = [10, 20, 50] as const

export function UsageSection({
  usage,
  days,
  refreshing = false,
  onDaysChange,
  onRefresh,
}: {
  usage: UsageSummary | undefined
  days: number
  refreshing?: boolean
  onDaysChange: (days: number) => void
  onRefresh: () => void
}) {
  const recent = usage?.recent || []
  const recentLimit = usage?.recent_limit || 100
  const totalRequests = usage?.total_requests ?? 0
  const isDetailCapped = totalRequests > recent.length

  const [statusFilter, setStatusFilter] = useState<'all' | 'ok' | 'error'>('all')
  const [modelFilter, setModelFilter] = useState<string>('__all__')
  const [userFilter, setUserFilter] = useState<string>('__all__')
  const [keyword, setKeyword] = useState('')
  const [page, setPage] = useState(1)
  const [pageSize, setPageSize] = useState<number>(20)

  const modelOptions = useMemo(
    () => [...new Set(recent.map((r) => r.model_name).filter(Boolean))].sort(),
    [recent],
  )
  const userOptions = useMemo(
    () =>
      [...new Set(recent.map((r) => (r.username || r.user_id || '').trim()).filter(Boolean))].sort(),
    [recent],
  )

  const statusCounts = useMemo(() => {
    let ok = 0
    let error = 0
    for (const r of recent) {
      if (r.status === 'ok') ok += 1
      else error += 1
    }
    return { all: recent.length, ok, error }
  }, [recent])

  const filtered = useMemo(() => {
    const q = keyword.trim().toLowerCase()
    return recent.filter((row) => {
      if (statusFilter === 'ok' && row.status !== 'ok') return false
      if (statusFilter === 'error' && row.status === 'ok') return false
      if (modelFilter !== '__all__' && row.model_name !== modelFilter) return false
      const userName = (row.username || row.user_id || '').trim()
      if (userFilter !== '__all__' && userName !== userFilter) return false
      if (q) {
        const hay = `${userName} ${row.model_name} ${row.provider} ${row.status} ${row.error_message || ''} ${row.endpoint_url || ''}`.toLowerCase()
        if (!hay.includes(q)) return false
      }
      return true
    })
  }, [recent, statusFilter, modelFilter, userFilter, keyword])

  const hasFilters =
    statusFilter !== 'all' || modelFilter !== '__all__' || userFilter !== '__all__' || keyword.trim().length > 0

  const totalPages = Math.max(1, Math.ceil(filtered.length / pageSize))
  const safePage = Math.min(page, totalPages)
  const pageStart = (safePage - 1) * pageSize
  const pagedRows = filtered.slice(pageStart, pageStart + pageSize)

  useEffect(() => {
    setPage(1)
  }, [days, statusFilter, modelFilter, userFilter, keyword, pageSize])

  const dayLabel = days === 1 ? '近 24 小时' : `近 ${days} 天`

  return (
    <div className="flex flex-col gap-4 pb-16">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <ToggleGroup
          type="single"
          variant="outline"
          spacing={0}
          aria-label="统计时间范围"
          value={String(days)}
          onValueChange={(v) => {
            if (v) onDaysChange(Number(v))
          }}
        >
          {USAGE_DAY_OPTIONS.map((opt) => (
            <ToggleGroupItem key={opt.value} value={opt.value} className="text-xs">
              {opt.label}
            </ToggleGroupItem>
          ))}
        </ToggleGroup>
        <Button variant="outline" size="sm" disabled={refreshing} onClick={onRefresh}>
          <RefreshCw data-icon="inline-start" className={refreshing ? 'animate-spin' : undefined} />
          刷新
        </Button>
      </div>

      <div className="ai-overview">
        <Card size="sm">
          <CardContent className="flex flex-col gap-1">
            <span className="ai-overview-label">总请求数（{dayLabel}）</span>
            <div className="ai-overview-value">
              <span>{totalRequests.toLocaleString()}</span>
              <small>异常 {(usage?.error_requests ?? 0).toLocaleString()}</small>
            </div>
          </CardContent>
        </Card>
        <Card size="sm">
          <CardContent className="flex flex-col gap-1">
            <span className="ai-overview-label">输入 Tokens</span>
            <div className="ai-overview-value">
              <span>{(usage?.total_input_tokens ?? 0).toLocaleString()}</span>
              {(usage?.total_cached_tokens ?? 0) > 0 && (
                <small>缓存 {(usage?.total_cached_tokens ?? 0).toLocaleString()}</small>
              )}
            </div>
          </CardContent>
        </Card>
        <Card size="sm">
          <CardContent className="flex flex-col gap-1">
            <span className="ai-overview-label">输出 Tokens</span>
            <div className="ai-overview-value">
              <span>{(usage?.total_output_tokens ?? 0).toLocaleString()}</span>
            </div>
          </CardContent>
        </Card>
        <Card size="sm">
          <CardContent className="flex flex-col gap-1">
            <span className="ai-overview-label">估算费用</span>
            <div className="ai-overview-value">
              <span>${(usage?.total_cost_usd ?? 0).toFixed(4)}</span>
            </div>
          </CardContent>
        </Card>
      </div>

      {/* 明细范围说明横幅 */}
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border bg-muted/35 px-3 py-2 text-xs text-muted-foreground">
        <div className="flex items-center gap-1.5">
          <Info className="size-3.5 shrink-0 text-foreground/70" />
          <span>
            上方汇总指标统计 <strong className="text-foreground">{dayLabel}</strong> 全量请求；下方调用明细
            <strong className="text-foreground">仅展示最近 {recentLimit} 条</strong>记录。
          </span>
        </div>
        {isDetailCapped && (
          <Badge variant="outline" className="border-amber-500/40 bg-amber-500/10 text-[11px] text-amber-700 dark:text-amber-300">
            共 {totalRequests.toLocaleString()} 条，已截断展示最近 {recent.length} 条
          </Badge>
        )}
      </div>

      {/* 明细筛选栏（针对最近 100 条明细） */}
      <div className="filters">
        <ToggleGroup
          type="single"
          variant="outline"
          spacing={0}
          aria-label="状态筛选"
          value={statusFilter}
          onValueChange={(v) => v && setStatusFilter(v as 'all' | 'ok' | 'error')}
        >
          <ToggleGroupItem value="all" className="text-xs">
            全部 {statusCounts.all}
          </ToggleGroupItem>
          <ToggleGroupItem value="ok" className="text-xs">
            成功 {statusCounts.ok}
          </ToggleGroupItem>
          <ToggleGroupItem value="error" className="text-xs">
            异常 {statusCounts.error}
          </ToggleGroupItem>
        </ToggleGroup>

        <div className="relative w-56">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            className="h-8 pl-8 text-xs"
            placeholder="搜索模型、用户或错误信息"
            value={keyword}
            onChange={(e) => setKeyword(e.target.value)}
          />
        </div>

        {modelOptions.length > 0 && (
          <div className="w-44">
            <Select value={modelFilter} onValueChange={setModelFilter}>
              <SelectTrigger className="h-8 w-full text-xs">
                <SelectValue placeholder="全部模型" />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="__all__" className="text-xs">
                  全部模型
                </SelectItem>
                {modelOptions.map((m) => (
                  <SelectItem key={m} value={m} className="text-xs">
                    {m}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        )}

        {userOptions.length > 1 && (
          <div className="w-36">
            <Select value={userFilter} onValueChange={setUserFilter}>
              <SelectTrigger className="h-8 w-full text-xs">
                <SelectValue placeholder="全部用户" />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="__all__" className="text-xs">
                  全部用户
                </SelectItem>
                {userOptions.map((u) => (
                  <SelectItem key={u} value={u} className="text-xs">
                    {u}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        )}

        {hasFilters && (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="h-8 px-2 text-xs text-muted-foreground"
            onClick={() => {
              setStatusFilter('all')
              setModelFilter('__all__')
              setUserFilter('__all__')
              setKeyword('')
            }}
          >
            <X className="size-3.5" />
            重置筛选
          </Button>
        )}
      </div>

      <div className="table-scroll">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>时间</TableHead>
              <TableHead>用户</TableHead>
              <TableHead>模型</TableHead>
              <TableHead>输入 / 输出</TableHead>
              <TableHead>耗时</TableHead>
              <TableHead>状态</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {pagedRows.length === 0 ? (
              <TableRow>
                <TableCell colSpan={6} className="py-10 text-center text-muted-foreground">
                  {recent.length === 0 ? '暂无调用记录' : '没有符合当前筛选条件的明细记录'}
                </TableCell>
              </TableRow>
            ) : (
              pagedRows.map((row) => (
                <TableRow key={row.id}>
                  <TableCell className="whitespace-nowrap font-mono text-xs text-muted-foreground">
                    {new Date(row.created_at).toLocaleString()}
                  </TableCell>
                  <TableCell className="text-xs">{row.username || row.user_id || '-'}</TableCell>
                  <TableCell className="text-xs font-medium">{row.model_name}</TableCell>
                  <TableCell className="font-mono text-xs tabular-nums">
                    {row.input_tokens.toLocaleString()} / {row.output_tokens.toLocaleString()}
                  </TableCell>
                  <TableCell className="font-mono text-xs tabular-nums">{row.latency_ms} ms</TableCell>
                  <TableCell>
                    <div className="flex flex-col items-start gap-0.5">
                      <Badge
                        variant={row.status === 'ok' ? 'secondary' : 'destructive'}
                        title={row.error_message || undefined}
                      >
                        {row.status}
                      </Badge>
                      {row.status !== 'ok' && row.error_message && (
                        <span
                          className="max-w-52 truncate text-[11px] text-destructive"
                          title={row.error_message}
                        >
                          {row.error_message}
                        </span>
                      )}
                    </div>
                  </TableCell>
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </div>

      {/* 明细分页栏 */}
      {filtered.length > 0 && (
        <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
          <span>
            显示第 <strong className="text-foreground">{pageStart + 1}</strong>–
            <strong className="text-foreground">{Math.min(pageStart + pageSize, filtered.length)}</strong> 条，
            {hasFilters ? `筛选命中 ${filtered.length} 条 / ` : ''}
            明细共 {recent.length} 条（上限最近 {recentLimit} 条）
          </span>
          <div className="flex items-center gap-2">
            <Select value={String(pageSize)} onValueChange={(v) => setPageSize(Number(v))}>
              <SelectTrigger className="h-7 w-24 text-xs">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {USAGE_PAGE_SIZES.map((sz) => (
                  <SelectItem key={sz} value={String(sz)} className="text-xs">
                    {sz} 条 / 页
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <div className="flex items-center gap-1">
              <Button
                type="button"
                variant="outline"
                size="xs"
                disabled={safePage <= 1}
                onClick={() => setPage((p) => Math.max(1, p - 1))}
              >
                <ChevronLeft className="size-3.5" />
                上一页
              </Button>
              <span className="px-1.5 font-mono text-xs tabular-nums text-foreground">
                {safePage} / {totalPages}
              </span>
              <Button
                type="button"
                variant="outline"
                size="xs"
                disabled={safePage >= totalPages}
                onClick={() => setPage((p) => Math.min(totalPages, p + 1))}
              >
                下一页
                <ChevronRight className="size-3.5" />
              </Button>
            </div>
          </div>
        </div>
      )}
    </div>
  )
}
