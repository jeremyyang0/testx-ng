import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react'
import { Flame, LoaderCircle, Plus, RefreshCw, Save, Search, Trash2, Upload, User, Users, X, Zap } from 'lucide-react'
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
import {
  MemberMiniHeatmap,
  UsageHeatmapGrid,
  UsageModelShareBar,
} from '@/features/ai/components/usage-heatmap'
import { ALL_THINKING_LEVELS, PERMISSION_MODE_META, THINKING_LEVEL_META } from '@/features/ai/thinking'
import type {
  AiModelRecord,
  McpServerRecord,
  PermissionMode,
  SkillRecord,
  UsageSummary,
  UsageUserStat,
  WorkspaceAgentConfig,
} from '@/features/ai/types'
import {
  classifyMemberActivity,
  formatCompactTokens,
  formatUsdCost,
  memberInitial,
  sortMemberStats,
  type UsageHeatmapMetric,
  type UsageMemberSortKey,
} from '@/features/ai/usage-heatmap-utils'
import { cn } from '@/lib/utils'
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
  { value: '30', label: '近 30 天' },
  { value: '90', label: '近 90 天' },
  { value: '180', label: '近 180 天' },
] as const

const HEATMAP_METRIC_OPTIONS: Array<{
  value: UsageHeatmapMetric
  label: string
  teamOnly?: boolean
}> = [
  { value: 'tokens', label: '总 Tokens' },
  { value: 'requests', label: '请求次数' },
  { value: 'cost', label: '估算费用' },
  { value: 'users', label: '活跃人数', teamOnly: true },
]

const MEMBER_SORT_OPTIONS: Array<{ value: UsageMemberSortKey; label: string }> = [
  { value: 'tokens', label: '按总 Tokens 排序' },
  { value: 'requests', label: '按请求次数排序' },
  { value: 'active_days', label: '按活跃天数排序' },
  { value: 'cost', label: '按估算费用排序' },
]

export function UsageSection({
  teamUsage,
  activeUsage,
  days,
  selectedUserId,
  refreshing = false,
  onDaysChange,
  onSelectUserId,
  onRefresh,
}: {
  teamUsage: UsageSummary | undefined
  activeUsage: UsageSummary | undefined
  days: number
  selectedUserId: string | null
  refreshing?: boolean
  onDaysChange: (days: number) => void
  onSelectUserId: (userId: string | null) => void
  onRefresh: () => void
}) {
  const [metric, setMetric] = useState<UsageHeatmapMetric>('tokens')
  const [memberKeyword, setMemberKeyword] = useState('')
  const [sortBy, setSortBy] = useState<UsageMemberSortKey>('tokens')

  const effectiveUsage = activeUsage ?? teamUsage
  const allMembers = teamUsage?.by_user || []
  const selectedMember: UsageUserStat | null = useMemo(
    () => (selectedUserId ? allMembers.find((u) => u.user_id === selectedUserId) ?? null : null),
    [allMembers, selectedUserId],
  )
  const isUserScope = Boolean(selectedUserId)
  const effectiveMetric: UsageHeatmapMetric = isUserScope && metric === 'users' ? 'tokens' : metric

  const totalRequests = effectiveUsage?.total_requests ?? 0
  const errorRequests = effectiveUsage?.error_requests ?? 0
  const totalInput = effectiveUsage?.total_input_tokens ?? 0
  const totalOutput = effectiveUsage?.total_output_tokens ?? 0
  const totalCached = effectiveUsage?.total_cached_tokens ?? 0
  const totalTokens = totalInput + totalOutput
  const totalCost = effectiveUsage?.total_cost_usd ?? 0
  const activeUsers = effectiveUsage?.active_users ?? 0
  const activeDays = effectiveUsage?.active_days ?? 0
  const streakDays = effectiveUsage?.current_streak_days ?? 0
  const cacheHitRate = totalInput > 0 ? Math.min(100, (totalCached / totalInput) * 100) : 0
  const errorRate = totalRequests > 0 ? (errorRequests / totalRequests) * 100 : 0

  const teamTotalTokens = useMemo(
    () => allMembers.reduce((sum, u) => sum + u.total_tokens, 0),
    [allMembers],
  )

  const filteredMembers = useMemo(() => {
    const q = memberKeyword.trim().toLowerCase()
    const list = q
      ? allMembers.filter((u) => {
          const hay = `${u.username} ${u.user_id} ${u.top_model || ''}`.toLowerCase()
          return hay.includes(q)
        })
      : allMembers
    return sortMemberStats(list, sortBy)
  }, [allMembers, memberKeyword, sortBy])

  const dayLabel = `近 ${days} 天`
  const daily = effectiveUsage?.daily_heatmap || []
  const byModel = effectiveUsage?.by_model || []

  return (
    <div className="flex flex-col gap-4 pb-16">
      {/* 顶部时间范围切换与刷新 */}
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

      {/* 成员钻取状态条 */}
      {isUserScope && (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--ai-accent)]/35 bg-[var(--ai-accent-soft)] px-3 py-2 text-xs">
          <div className="flex items-center gap-2">
            <User className="size-3.5 text-[var(--ai-accent)]" />
            <span>
              当前正在查看成员{' '}
              <strong className="text-foreground">
                {selectedMember?.username || selectedUserId}
              </strong>{' '}
              的 {dayLabel} 个人热力图与模型分布
            </span>
          </div>
          <Button
            type="button"
            variant="outline"
            size="xs"
            className="h-6 bg-background/80 text-xs"
            onClick={() => onSelectUserId(null)}
          >
            <X className="size-3" />
            返回全部成员
          </Button>
        </div>
      )}

      {/* 顶部 4 格核心 KPI */}
      <div className="ai-overview">
        <Card size="sm">
          <CardContent className="flex flex-col gap-1">
            <span className="ai-overview-label">
              {isUserScope ? `个人活跃天数（${dayLabel}）` : `活跃成员（${dayLabel}）`}
            </span>
            <div className="ai-overview-value">
              <span>{isUserScope ? `${activeDays} / ${days}` : activeUsers.toLocaleString()}</span>
              <small>
                {isUserScope
                  ? streakDays > 0
                    ? `连续活跃 ${streakDays} 天`
                    : `${selectedMember?.sessions ?? 0} 个会话`
                  : `活跃 ${activeDays} 天`}
              </small>
            </div>
          </CardContent>
        </Card>
        <Card size="sm">
          <CardContent className="flex flex-col gap-1">
            <span className="ai-overview-label">总 Tokens（{dayLabel}）</span>
            <div className="ai-overview-value">
              <span>{formatCompactTokens(totalTokens)}</span>
              <small>
                输入 {formatCompactTokens(totalInput)} · 输出 {formatCompactTokens(totalOutput)}
                {cacheHitRate > 0 ? ` · 缓存 ${cacheHitRate.toFixed(0)}%` : ''}
              </small>
            </div>
          </CardContent>
        </Card>
        <Card size="sm">
          <CardContent className="flex flex-col gap-1">
            <span className="ai-overview-label">总请求数</span>
            <div className="ai-overview-value">
              <span>{totalRequests.toLocaleString()}</span>
              <small>
                {errorRequests > 0
                  ? `异常 ${errorRequests.toLocaleString()} (${errorRate.toFixed(1)}%)`
                  : '无异常请求'}
              </small>
            </div>
          </CardContent>
        </Card>
        <Card size="sm">
          <CardContent className="flex flex-col gap-1">
            <span className="ai-overview-label">估算费用</span>
            <div className="ai-overview-value">
              <span>{formatUsdCost(totalCost)}</span>
              <small>
                {activeDays > 0
                  ? `日均 ${formatUsdCost(totalCost / activeDays)}`
                  : '按模型配置单价估算'}
              </small>
            </div>
          </CardContent>
        </Card>
      </div>

      {/* 主视觉区：全宽自适应热力图 + 紧凑模型消耗占比条 */}
      <Card>
        <CardContent className="flex flex-col gap-4 pt-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <h3 className="text-sm font-semibold text-foreground">
                {isUserScope
                  ? `${selectedMember?.username || selectedUserId} · ${dayLabel}活跃热力图`
                  : `团队 AI 活跃热力图（${dayLabel}）`}
              </h3>
              {streakDays > 0 && (
                <Badge
                  variant="outline"
                  className="gap-1 border-[var(--ai-accent)]/30 bg-[var(--ai-accent-soft)] text-[11px] font-medium text-[var(--ai-accent)]"
                >
                  <Flame className="size-3" />
                  连续 {streakDays} 天活跃
                </Badge>
              )}
            </div>
            <ToggleGroup
              type="single"
              variant="outline"
              spacing={0}
              aria-label="热力图指标"
              value={effectiveMetric}
              onValueChange={(v) => v && setMetric(v as UsageHeatmapMetric)}
            >
              {HEATMAP_METRIC_OPTIONS.filter((opt) => !(isUserScope && opt.teamOnly)).map((opt) => (
                <ToggleGroupItem key={opt.value} value={opt.value} className="h-7 px-2.5 text-xs">
                  {opt.label}
                </ToggleGroupItem>
              ))}
            </ToggleGroup>
          </div>

          <UsageHeatmapGrid
            daily={daily}
            days={days}
            metric={effectiveMetric}
            mode={isUserScope ? 'personal' : 'team'}
          />

          <UsageModelShareBar models={byModel} />
        </CardContent>
      </Card>

      {/* 成员使用统计榜单（支持搜索、排序与点击钻取个人热力图） */}
      <Card>
        <CardContent className="flex flex-col gap-3 pt-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <Users className="size-4 text-muted-foreground" />
              <h3 className="text-sm font-semibold text-foreground">成员使用统计</h3>
              <Badge variant="secondary" className="font-mono text-[11px] tabular-nums">
                {allMembers.length} 人
              </Badge>
              <span className="hidden text-xs text-muted-foreground sm:inline">
                点击任意成员可切换查看其个人热力图
              </span>
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <div className="relative w-48">
                <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
                <Input
                  className="h-8 pl-8 text-xs"
                  placeholder="搜索成员或主力模型"
                  value={memberKeyword}
                  onChange={(e) => setMemberKeyword(e.target.value)}
                />
              </div>
              <Select value={sortBy} onValueChange={(v) => setSortBy(v as UsageMemberSortKey)}>
                <SelectTrigger className="h-8 w-40 text-xs">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {MEMBER_SORT_OPTIONS.map((opt) => (
                    <SelectItem key={opt.value} value={opt.value} className="text-xs">
                      {opt.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          </div>

          {filteredMembers.length === 0 ? (
            <div className="rounded-lg border border-dashed py-10 text-center text-xs text-muted-foreground">
              {allMembers.length === 0
                ? `${dayLabel}内暂无成员调用记录`
                : '没有匹配的成员，请调整搜索关键词'}
            </div>
          ) : (
            <div className="divide-y divide-border/70 overflow-hidden rounded-lg border border-border/80">
              {filteredMembers.map((member, idx) => {
                const selected = selectedUserId === member.user_id
                const sharePct =
                  teamTotalTokens > 0 ? (member.total_tokens / teamTotalTokens) * 100 : 0
                const activity = classifyMemberActivity(member.last_active_at)
                const memberCacheRate =
                  member.input_tokens > 0
                    ? Math.min(100, (member.cached_tokens / member.input_tokens) * 100)
                    : 0

                return (
                  <button
                    key={member.user_id}
                    type="button"
                    onClick={() => onSelectUserId(selected ? null : member.user_id)}
                    className={cn(
                      'flex w-full flex-wrap items-center gap-x-4 gap-y-2 px-3.5 py-2.5 text-left transition-colors hover:bg-muted/45 md:flex-nowrap',
                      selected && 'bg-[var(--ai-accent-soft)]/70 hover:bg-[var(--ai-accent-soft)]',
                    )}
                  >
                    {/* 排名 + 头像 + 成员名与活跃状态 */}
                    <div className="flex min-w-0 flex-1 items-center gap-3">
                      <span
                        className={cn(
                          'w-5 shrink-0 text-center font-mono text-xs font-semibold tabular-nums',
                          idx < 3 ? 'text-[var(--ai-accent)]' : 'text-muted-foreground',
                        )}
                      >
                        {idx + 1}
                      </span>
                      <div className="relative flex size-8 shrink-0 items-center justify-center rounded-full border border-border bg-secondary text-xs font-semibold text-foreground">
                        {memberInitial(member.username || member.user_id)}
                        <span
                          className={cn(
                            'absolute -right-0.5 -bottom-0.5 size-2.5 rounded-full border-2 border-card',
                            activity.isToday
                              ? 'bg-emerald-500'
                              : activity.isRecent
                                ? 'bg-amber-400'
                                : 'bg-muted-foreground/40',
                          )}
                          title={activity.label}
                        />
                      </div>

                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="truncate text-sm font-medium text-foreground">
                            {member.username || member.user_id}
                          </span>
                          {selected && (
                            <Badge
                              variant="outline"
                              className="h-4 border-[var(--ai-accent)]/40 bg-background/80 px-1.5 text-[10px] text-[var(--ai-accent)]"
                            >
                              查看中
                            </Badge>
                          )}
                          <span className="text-[11px] text-muted-foreground">{activity.label}</span>
                          {member.top_model && (
                            <Badge variant="outline" className="h-4 max-w-36 truncate px-1.5 text-[10px] font-normal">
                              {member.top_model}
                            </Badge>
                          )}
                        </div>
                        {/* 团队消耗占比条 + 会话与缓存摘要 */}
                        <div className="mt-1 flex items-center gap-2">
                          <div className="h-1.5 w-24 shrink-0 overflow-hidden rounded-full bg-muted sm:w-32">
                            <div
                              className="h-full rounded-full bg-[var(--ai-accent)]"
                              style={{ width: `${Math.max(sharePct > 0 ? 3 : 0, sharePct)}%` }}
                            />
                          </div>
                          <span className="font-mono text-[11px] text-muted-foreground tabular-nums">
                            占比 {sharePct.toFixed(1)}%
                          </span>
                          <span className="hidden text-[11px] text-muted-foreground sm:inline">
                            · {member.sessions} 会话
                            {memberCacheRate > 0 ? ` · 缓存 ${memberCacheRate.toFixed(0)}%` : ''}
                          </span>
                        </div>
                      </div>
                    </div>

                    {/* 近 14 天微型热力条 */}
                    <div className="hidden flex-col items-end gap-0.5 lg:flex">
                      <MemberMiniHeatmap days={member.recent_14d || []} />
                      <span className="text-[10px] text-muted-foreground">近 14 天节奏</span>
                    </div>

                    {/* 右侧定量指标：总 Tokens / 请求与活跃天 / 费用 */}
                    <div className="ml-auto flex shrink-0 items-center gap-4 text-right sm:gap-6">
                      <div className="w-20">
                        <div className="font-mono text-sm font-semibold text-foreground tabular-nums">
                          {formatCompactTokens(member.total_tokens)}
                        </div>
                        <div className="text-[10px] text-muted-foreground">总 Tokens</div>
                      </div>
                      <div className="w-20">
                        <div className="font-mono text-xs font-medium text-foreground tabular-nums">
                          {member.requests.toLocaleString()} 次
                        </div>
                        <div className="text-[10px] text-muted-foreground">
                          活跃 {member.active_days} 天
                        </div>
                      </div>
                      <div className="w-16">
                        <div className="font-mono text-xs font-medium text-foreground tabular-nums">
                          {formatUsdCost(member.cost_usd)}
                        </div>
                        <div className="text-[10px] text-muted-foreground">
                          {member.error_requests > 0 ? (
                            <span className="text-destructive">{member.error_requests} 异常</span>
                          ) : (
                            '估算费用'
                          )}
                        </div>
                      </div>
                    </div>
                  </button>
                )
              })}
            </div>
          )}
        </CardContent>
      </Card>
    </div>
  )
}
