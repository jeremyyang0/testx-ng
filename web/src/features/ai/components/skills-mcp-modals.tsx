import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react'
import { useQuery } from '@tanstack/react-query'
import {
  AlertTriangle,
  FileCode2,
  FileText,
  FolderCode,
  LoaderCircle,
  Plus,
  RefreshCw,
  Search,
  ShieldCheck,
  Trash2,
  Upload,
  Zap,
} from 'lucide-react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Field, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { Textarea } from '@/components/ui/textarea'
import { cn } from '@/lib/utils'
import { aiApi } from '../api'
import type { McpServerRecord, SkillRecord, UserWorkspacePrefs, WorkspaceSkillsSnapshot } from '../types'

function Tag({ children }: { children: string }) {
  return (
    <span className="shrink-0 rounded-sm border px-1.5 py-px text-[11px] leading-4 text-muted-foreground">
      {children}
    </span>
  )
}

function SearchBox({ value, onChange, placeholder }: { value: string; onChange: (v: string) => void; placeholder: string }) {
  return (
    <div className="relative">
      <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
      <Input
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder}
        aria-label={placeholder}
        className="h-8 pl-8 text-xs"
      />
    </div>
  )
}

export function SkillsDialog({
  open,
  onOpenChange,
  sessionId = null,
  skills,
  workspaceSkills = null,
  initialFilter = 'all',
  refreshingWorkspaceSkills = false,
  prefs,
  allowUserSkills,
  onChanged,
  onRefreshWorkspaceSkills,
  onToggleWorkspaceSkill,
}: {
  open: boolean
  onOpenChange: (v: boolean) => void
  sessionId?: string | null
  skills: { global: SkillRecord[]; user: SkillRecord[] }
  workspaceSkills?: WorkspaceSkillsSnapshot | null
  initialFilter?: 'all' | 'workspace' | 'user' | 'global'
  refreshingWorkspaceSkills?: boolean
  prefs: UserWorkspacePrefs
  allowUserSkills: boolean
  onChanged: () => void
  onRefreshWorkspaceSkills?: () => void
  onToggleWorkspaceSkill?: (skillId: string, enable: boolean) => Promise<void>
}) {
  const [keyword, setKeyword] = useState('')
  const [filter, setFilter] = useState<'all' | 'workspace' | 'user' | 'global'>(initialFilter)
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [previewFile, setPreviewFile] = useState<string>('')
  const [creating, setCreating] = useState(false)
  const [name, setName] = useState('')
  const [description, setDescription] = useState('')
  const [content, setContent] = useState('')
  const [saving, setSaving] = useState(false)
  const fileRef = useRef<HTMLInputElement>(null)

  const hasWorkspaceTarget = Boolean(workspaceSkills?.machine_code && workspaceSkills?.work_dir)
  const workspaceList = workspaceSkills?.skills || []
  const disabledPlatformSet = useMemo(() => new Set(prefs.disabled_skill_ids || []), [prefs.disabled_skill_ids])
  const disabledWorkspaceSet = useMemo(
    () => new Set(workspaceSkills?.disabled_skill_ids || []),
    [workspaceSkills?.disabled_skill_ids],
  )

  useEffect(() => {
    if (open) {
      setFilter(initialFilter === 'workspace' && !hasWorkspaceTarget ? 'all' : initialFilter)
      setPreviewFile('')
    }
  }, [open, initialFilter, hasWorkspaceTarget])

  const all = useMemo(
    () => [...workspaceList, ...skills.user, ...skills.global],
    [workspaceList, skills.global, skills.user],
  )
  const visible = useMemo(() => {
    const q = keyword.trim().toLowerCase()
    return all.filter((s) => {
      if (filter === 'workspace' && s.scope !== 'workspace') return false
      if (filter === 'user' && s.scope !== 'user') return false
      if (filter === 'global' && (s.scope === 'user' || s.scope === 'workspace')) return false
      if (
        q &&
        !`${s.name} ${s.slug} ${s.description} ${s.workspace?.relative_dir || ''}`
          .toLowerCase()
          .includes(q)
      ) {
        return false
      }
      return true
    })
  }, [all, filter, keyword])

  const selected = visible.find((s) => s.id === selectedId) ?? visible[0] ?? null
  const isSelectedWorkspace = selected?.scope === 'workspace'

  useEffect(() => {
    setPreviewFile('')
  }, [selected?.id])

  const workspaceManifestQuery = useQuery({
    queryKey: ['ai-workspace-skill-preview', sessionId, selected?.slug, ''],
    queryFn: () => aiApi.previewSessionWorkspaceSkill(sessionId!, selected!.slug),
    enabled: Boolean(open && sessionId && isSelectedWorkspace && selected?.slug),
    retry: false,
    staleTime: 15_000,
  })

  const workspacePreviewQuery = useQuery({
    queryKey: ['ai-workspace-skill-preview', sessionId, selected?.slug, previewFile],
    queryFn: () => aiApi.previewSessionWorkspaceSkill(sessionId!, selected!.slug, previewFile || undefined),
    enabled: Boolean(open && sessionId && isSelectedWorkspace && selected?.slug && previewFile),
    retry: false,
    staleTime: 15_000,
  })

  const activeWorkspaceDoc = previewFile ? workspacePreviewQuery.data?.doc : workspaceManifestQuery.data?.doc
  const activeWorkspaceLoading = previewFile
    ? workspacePreviewQuery.isLoading
    : workspaceManifestQuery.isLoading
  const activeWorkspaceError = previewFile ? workspacePreviewQuery.error : workspaceManifestQuery.error
  const manifestReferences = workspaceManifestQuery.data?.doc.references || []
  const manifestScripts = workspaceManifestQuery.data?.doc.scripts || []

  const isSkillEnabled = (skill: SkillRecord) =>
    skill.scope === 'workspace'
      ? !disabledWorkspaceSet.has(skill.id)
      : !disabledPlatformSet.has(skill.id)

  const toggleSkill = async (skill: SkillRecord, enable: boolean) => {
    if (skill.scope === 'workspace') {
      if (!onToggleWorkspaceSkill) return
      try {
        await onToggleWorkspaceSkill(skill.id, enable)
      } catch (e) {
        toast.error((e as Error).message)
      }
      return
    }
    const next = new Set(disabledPlatformSet)
    if (enable) next.delete(skill.id)
    else next.add(skill.id)
    try {
      await aiApi.savePrefs({ ...prefs, disabled_skill_ids: Array.from(next) })
      onChanged()
    } catch (e) {
      toast.error((e as Error).message)
    }
  }

  const handleUploadZip = async (file: File | undefined) => {
    if (!file) return
    setSaving(true)
    try {
      const created = await aiApi.uploadUserSkillZip(file)
      toast.success(`技能 ${created.name} 已上传`)
      setCreating(false)
      setSelectedId(created.id)
      onChanged()
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setSaving(false)
      if (fileRef.current) fileRef.current.value = ''
    }
  }

  const handleCreate = async (e: FormEvent) => {
    e.preventDefault()
    if (!name.trim() || !content.trim()) {
      toast.error('请填写技能名称和 Markdown 正文')
      return
    }
    setSaving(true)
    try {
      const created = await aiApi.createUserSkill({
        name: name.trim(),
        description: description.trim(),
        content,
      })
      toast.success('个人技能已保存')
      setName('')
      setDescription('')
      setContent('')
      setCreating(false)
      setSelectedId(created.id)
      onChanged()
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setSaving(false)
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="flex h-[min(640px,calc(100vh-4rem))] flex-col gap-3 rounded-lg p-0 sm:max-w-4xl">
        <DialogHeader className="flex-row items-end justify-between gap-4 px-5 pt-5">
          <div className="space-y-1">
            <DialogTitle>技能</DialogTitle>
            <DialogDescription className="text-xs">
              开启的技能会在新会话中加载，可在输入框中用 / 调用。
            </DialogDescription>
          </div>
          <div className="mr-6 flex shrink-0 items-center gap-2">
            {hasWorkspaceTarget && onRefreshWorkspaceSkills && (
              <Button
                size="sm"
                variant="outline"
                disabled={refreshingWorkspaceSkills}
                onClick={() => onRefreshWorkspaceSkills()}
              >
                <RefreshCw
                  className={cn(refreshingWorkspaceSkills && 'animate-spin')}
                  data-icon="inline-start"
                />
                刷新目录技能
              </Button>
            )}
            {allowUserSkills && (
              <>
                <input
                  ref={fileRef}
                  type="file"
                  accept=".zip,application/zip"
                  className="hidden"
                  onChange={(e) => void handleUploadZip(e.target.files?.[0])}
                />
                <Button size="sm" variant="outline" disabled={saving} onClick={() => fileRef.current?.click()}>
                  <Upload data-icon="inline-start" />
                  上传 ZIP
                </Button>
                <Button size="sm" variant={creating ? 'secondary' : 'outline'} onClick={() => setCreating((v) => !v)}>
                  <Plus data-icon="inline-start" />
                  {creating ? '返回列表' : '编写技能'}
                </Button>
              </>
            )}
          </div>
        </DialogHeader>

        <div className="mx-5 mb-5 grid min-h-0 flex-1 grid-cols-[minmax(0,17rem)_minmax(0,1fr)] overflow-hidden rounded-md border">
          <div className="flex min-h-0 flex-col border-r">
            <div className="space-y-2 border-b p-2.5">
              <SearchBox value={keyword} onChange={setKeyword} placeholder="搜索技能" />
              <div className="flex flex-wrap gap-1" role="tablist" aria-label="技能来源">
                {(
                  [
                    ['all', '全部', all.length],
                    ...(hasWorkspaceTarget ? ([['workspace', '当前目录', workspaceList.length]] as const) : []),
                    ['user', '个人', skills.user.length],
                    ['global', '平台', skills.global.length],
                  ] as const
                ).map(([val, label, count]) => (
                  <button
                    key={val}
                    type="button"
                    role="tab"
                    aria-selected={filter === val}
                    onClick={() => setFilter(val)}
                    className={cn(
                      'rounded-sm px-2 py-0.5 text-xs transition-colors',
                      filter === val ? 'bg-primary text-primary-foreground' : 'text-muted-foreground hover:bg-muted',
                    )}
                  >
                    {label} {count}
                  </button>
                ))}
              </div>
              {hasWorkspaceTarget && workspaceSkills?.error && (
                <div className="flex items-start gap-1.5 rounded border border-amber-500/35 bg-amber-500/10 px-2 py-1.5 text-[11px] text-amber-800 dark:text-amber-300">
                  <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
                  <span className="min-w-0 break-all">{workspaceSkills.error}</span>
                </div>
              )}
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto">
              {visible.length === 0 ? (
                <p className="px-3 py-6 text-center text-xs text-muted-foreground">
                  {filter === 'workspace'
                    ? '当前工作目录下未发现 .agents/skills、.claude/skills、.codex/skills 或 skills 中的 SKILL.md'
                    : all.length
                      ? '没有匹配的技能'
                      : '还没有可用技能'}
                </p>
              ) : (
                visible.map((skill) => {
                  const active = !creating && selected?.id === skill.id
                  const enabled = isSkillEnabled(skill)
                  const tagLabel =
                    skill.scope === 'workspace'
                      ? '目录'
                      : skill.scope === 'user'
                        ? '个人'
                        : skill.is_builtin
                          ? '内置'
                          : '平台'
                  return (
                    <button
                      key={skill.id}
                      type="button"
                      onClick={() => {
                        setCreating(false)
                        setSelectedId(skill.id)
                      }}
                      className={cn(
                        'block w-full border-b px-3 py-2.5 text-left transition-colors last:border-b-0',
                        active ? 'bg-muted' : 'hover:bg-muted/50',
                      )}
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className={cn('truncate text-sm', enabled ? 'font-medium' : 'text-muted-foreground')}>
                          {skill.name}
                        </span>
                        <Tag>{tagLabel}</Tag>
                      </div>
                      <p className="mt-0.5 line-clamp-2 text-xs text-muted-foreground">
                        {skill.description || '没有说明'}
                      </p>
                    </button>
                  )
                })
              )}
            </div>
          </div>

          <div className="min-h-0 overflow-y-auto">
            {creating ? (
              <form onSubmit={handleCreate} className="space-y-4 p-5">
                <h3 className="text-base font-medium">新增个人 Markdown 技能</h3>
                <FieldGroup className="form-grid">
                  <Field>
                    <FieldLabel>技能名称</FieldLabel>
                    <Input required value={name} onChange={(e) => setName(e.target.value)} placeholder="如：接口回归排查规范" />
                  </Field>
                  <Field>
                    <FieldLabel>简短描述</FieldLabel>
                    <Input value={description} onChange={(e) => setDescription(e.target.value)} placeholder="说明适用场景" />
                  </Field>
                </FieldGroup>
                <Field>
                  <FieldLabel>SKILL.md 内容</FieldLabel>
                  <Textarea
                    required
                    rows={10}
                    className="font-mono text-xs"
                    value={content}
                    onChange={(e) => setContent(e.target.value)}
                    placeholder="# 规范标题&#10;1. 先检查..."
                  />
                </Field>
                <div className="flex justify-end gap-2">
                  <Button type="button" variant="outline" onClick={() => setCreating(false)}>
                    取消
                  </Button>
                  <Button type="submit" disabled={saving}>
                    {saving && <LoaderCircle className="animate-spin" data-icon="inline-start" />}
                    保存技能
                  </Button>
                </div>
              </form>
            ) : selected ? (
              <div className="space-y-4 p-5">
                <div className="flex items-start justify-between gap-4">
                  <div className="min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <h3 className="text-base font-medium [overflow-wrap:anywhere]">{selected.name}</h3>
                      <Tag>
                        {selected.scope === 'workspace'
                          ? '目录'
                          : selected.scope === 'user'
                            ? '个人'
                            : selected.is_builtin
                              ? '内置'
                              : '平台'}
                      </Tag>
                    </div>
                  </div>
                  <label className="flex shrink-0 items-center gap-2 text-xs text-muted-foreground">
                    {isSkillEnabled(selected) ? '已开启' : '已关闭'}
                    <Switch
                      checked={isSkillEnabled(selected)}
                      onCheckedChange={(v) => void toggleSkill(selected, v)}
                    />
                  </label>
                </div>
                <p className="text-sm leading-relaxed whitespace-pre-wrap [overflow-wrap:anywhere]">
                  {selected.description || '这个技能没有填写说明。'}
                </p>
                <dl className="grid grid-cols-[5.5rem_1fr] gap-y-1.5 border-t pt-4 text-xs">
                  <dt className="text-muted-foreground">来源</dt>
                  <dd>
                    {selected.scope === 'workspace'
                      ? '临时加载自当前会话绑定的工作目录（仅本会话生效，不写入平台技能库）'
                      : selected.scope === 'user'
                        ? '我创建的个人技能，仅在我的工作台可用'
                        : selected.is_builtin
                          ? '平台内置业务技能，默认开启'
                          : '平台共享技能'}
                  </dd>
                  {selected.scope === 'workspace' && selected.workspace && (
                    <>
                      <dt className="text-muted-foreground">目标机器</dt>
                      <dd className="font-mono">{selected.workspace.machine_code}</dd>
                      <dt className="text-muted-foreground">目录路径</dt>
                      <dd className="font-mono break-all" title={selected.workspace.remote_dir}>
                        {selected.workspace.relative_dir}
                      </dd>
                      <dt className="text-muted-foreground">执行边界</dt>
                      <dd className="inline-flex items-center gap-1 text-emerald-700 dark:text-emerald-300">
                        <ShieldCheck className="size-3.5 shrink-0" />
                        <span>工作区写入与脚本运行仅限目标测试机，平台侧绝不执行脚本</span>
                      </dd>
                    </>
                  )}
                  <dt className="text-muted-foreground">调用</dt>
                  <dd className="font-mono">/{selected.slug}</dd>
                </dl>

                {selected.scope === 'workspace' ? (
                  <div className="space-y-2.5 border-t pt-3">
                    {(manifestReferences.length > 0 || manifestScripts.length > 0 || previewFile) && (
                      <div className="flex flex-wrap items-center gap-1.5">
                        <button
                          type="button"
                          onClick={() => setPreviewFile('')}
                          className={cn(
                            'inline-flex items-center gap-1 rounded border px-2 py-0.5 font-mono text-[11px] transition-colors',
                            !previewFile
                              ? 'border-primary/40 bg-primary/10 text-primary'
                              : 'text-muted-foreground hover:bg-muted',
                          )}
                        >
                          <FolderCode className="size-3" />
                          SKILL.md
                        </button>
                        {manifestReferences.map((rf) => (
                          <button
                            key={rf}
                            type="button"
                            onClick={() => setPreviewFile(rf)}
                            className={cn(
                              'inline-flex items-center gap-1 rounded border px-2 py-0.5 font-mono text-[11px] transition-colors',
                              previewFile === rf
                                ? 'border-primary/40 bg-primary/10 text-primary'
                                : 'text-muted-foreground hover:bg-muted',
                            )}
                          >
                            <FileText className="size-3" />
                            {rf}
                          </button>
                        ))}
                        {manifestScripts.map((sf) => (
                          <button
                            key={sf}
                            type="button"
                            onClick={() => setPreviewFile(sf)}
                            title="仅在目标机运行，此处为只读源码预览"
                            className={cn(
                              'inline-flex items-center gap-1 rounded border px-2 py-0.5 font-mono text-[11px] transition-colors',
                              previewFile === sf
                                ? 'border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
                                : 'text-muted-foreground hover:bg-muted',
                            )}
                          >
                            <FileCode2 className="size-3" />
                            {sf}
                          </button>
                        ))}
                      </div>
                    )}
                    {activeWorkspaceLoading ? (
                      <div className="flex items-center gap-1.5 py-4 text-xs text-muted-foreground">
                        <LoaderCircle className="size-3.5 animate-spin" />
                        正在按需从目标测试机读取 {previewFile || 'SKILL.md'}…
                      </div>
                    ) : activeWorkspaceError ? (
                      <div className="rounded-md border border-amber-500/35 bg-amber-500/10 p-3 text-xs text-amber-800 dark:text-amber-300">
                        按需读取远程技能内容失败：{(activeWorkspaceError as Error)?.message}
                      </div>
                    ) : activeWorkspaceDoc ? (
                      <pre className="max-h-60 overflow-y-auto rounded-md border bg-muted/40 p-3 font-mono text-xs whitespace-pre-wrap">
                        {activeWorkspaceDoc.content}
                      </pre>
                    ) : null}
                  </div>
                ) : (
                  selected.content && (
                    <pre className="max-h-56 overflow-y-auto rounded-md border bg-muted/40 p-3 font-mono text-xs whitespace-pre-wrap">
                      {selected.content}
                    </pre>
                  )
                )}

                {selected.scope === 'user' && (
                  <div className="flex justify-end border-t pt-4">
                    <Button
                      size="sm"
                      variant="ghost"
                      className="text-destructive hover:text-destructive"
                      onClick={async () => {
                        try {
                          await aiApi.deleteUserSkill(selected.id)
                          toast.success('技能已删除')
                          onChanged()
                        } catch (e) {
                          toast.error((e as Error).message)
                        }
                      }}
                    >
                      <Trash2 data-icon="inline-start" />
                      删除
                    </Button>
                  </div>
                )}
              </div>
            ) : (
              <div className="flex h-full items-center justify-center p-6 text-center text-xs text-muted-foreground">
                技能包是 zip 压缩包，根目录包含 SKILL.md（写明 name 和 description）。
              </div>
            )}
          </div>
        </div>
      </DialogContent>
    </Dialog>
  )
}

export function McpDialog({
  open,
  onOpenChange,
  servers,
  prefs,
  allowUserMcp,
  onChanged,
}: {
  open: boolean
  onOpenChange: (v: boolean) => void
  servers: { global: McpServerRecord[]; user: McpServerRecord[] }
  prefs: UserWorkspacePrefs
  allowUserMcp: boolean
  onChanged: () => void
}) {
  const [keyword, setKeyword] = useState('')
  const [adding, setAdding] = useState(false)
  const [name, setName] = useState('')
  const [description, setDescription] = useState('')
  const [url, setUrl] = useState('')
  const [headersRaw, setHeadersRaw] = useState('')
  const [probing, setProbing] = useState(false)
  const [saving, setSaving] = useState(false)
  const [probeTools, setProbeTools] = useState<Array<{ name: string; description: string }> | null>(null)

  const disabledSet = useMemo(() => new Set(prefs.disabled_mcp_ids || []), [prefs.disabled_mcp_ids])
  const match = (m: McpServerRecord) => {
    const q = keyword.trim().toLowerCase()
    return !q || `${m.name} ${m.url} ${m.description}`.toLowerCase().includes(q)
  }
  const platform = servers.global.filter(match)
  const personal = servers.user.filter(match)

  const toggleMcp = async (id: string, enable: boolean) => {
    const next = new Set(disabledSet)
    if (enable) next.delete(id)
    else next.add(id)
    try {
      await aiApi.savePrefs({ ...prefs, disabled_mcp_ids: Array.from(next) })
      onChanged()
    } catch (e) {
      toast.error((e as Error).message)
    }
  }

  const parseHeaders = () => {
    const out: Record<string, string> = {}
    for (const line of headersRaw.split('\n')) {
      const idx = line.indexOf('=')
      if (idx > 0) out[line.slice(0, idx).trim()] = line.slice(idx + 1).trim()
    }
    return out
  }

  const handleProbe = async () => {
    if (!url.trim()) return toast.error('请填写服务地址')
    setProbing(true)
    setProbeTools(null)
    try {
      const res = await aiApi.probeUserMcpDraft({ name: name.trim(), url: url.trim(), headers: parseHeaders() })
      if (res.ok) {
        setProbeTools(res.tools)
        toast.success(`探测成功，发现 ${res.tools.length} 个工具`)
      } else {
        toast.error(res.message)
      }
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setProbing(false)
    }
  }

  const handleSave = async (e: FormEvent) => {
    e.preventDefault()
    if (!name.trim() || !url.trim()) return toast.error('请填写名称和服务地址')
    setSaving(true)
    try {
      await aiApi.createUserMcp({
        name: name.trim(),
        description: description.trim(),
        url: url.trim(),
        headers: parseHeaders(),
      })
      toast.success('个人 MCP 已保存')
      setName('')
      setDescription('')
      setUrl('')
      setHeadersRaw('')
      setProbeTools(null)
      setAdding(false)
      onChanged()
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setSaving(false)
    }
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) setAdding(false)
        onOpenChange(next)
      }}
    >
      <DialogContent className="flex max-h-[calc(100vh-4rem)] flex-col gap-4 rounded-lg p-5 sm:max-w-2xl">
        <DialogHeader className="space-y-1">
          <DialogTitle>{adding ? '添加远程 HTTP MCP' : 'MCP'}</DialogTitle>
          <DialogDescription className="text-xs">
            管理平台提供的远程 MCP 和你自己添加的 Streamable HTTP MCP。
          </DialogDescription>
        </DialogHeader>

        {adding ? (
          <form onSubmit={handleSave} className="space-y-4">
            <FieldGroup className="form-grid">
              <Field>
                <FieldLabel>名称</FieldLabel>
                <Input required value={name} onChange={(e) => setName(e.target.value)} placeholder="my-tools" />
              </Field>
              <Field>
                <FieldLabel>说明</FieldLabel>
                <Input value={description} onChange={(e) => setDescription(e.target.value)} placeholder="用途简介" />
              </Field>
            </FieldGroup>
            <Field>
              <FieldLabel>Streamable HTTP 服务地址</FieldLabel>
              <Input
                required
                type="url"
                className="font-mono text-xs"
                value={url}
                onChange={(e) => setUrl(e.target.value)}
                placeholder="https://mcp.internal/mcp"
              />
            </Field>
            <Field>
              <FieldLabel>请求头凭据（KEY=VALUE，每行一个）</FieldLabel>
              <Textarea
                rows={3}
                className="font-mono text-xs"
                value={headersRaw}
                onChange={(e) => setHeadersRaw(e.target.value)}
                placeholder="Authorization=Bearer xxx"
              />
              <p className="text-xs text-muted-foreground">凭据只写不读，AES-256-GCM 加密存储。</p>
            </Field>
            {probeTools && (
              <div className="rounded-md border bg-muted/40 p-2.5 text-xs">
                发现 {probeTools.length} 个工具：{probeTools.map((t) => t.name).join('、') || '无'}
              </div>
            )}
            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" className="mr-auto" disabled={probing} onClick={() => void handleProbe()}>
                {probing ? <LoaderCircle className="animate-spin" data-icon="inline-start" /> : <Zap data-icon="inline-start" />}
                探测工具
              </Button>
              <Button type="button" variant="outline" onClick={() => setAdding(false)}>
                取消
              </Button>
              <Button type="submit" disabled={saving}>
                {saving ? '保存中…' : '保存'}
              </Button>
            </div>
          </form>
        ) : (
          <div className="min-h-0 space-y-6 overflow-y-auto">
            <SearchBox value={keyword} onChange={setKeyword} placeholder="搜索 MCP" />

            <section className="space-y-2">
              <h3 className="font-mono text-[11px] tracking-wider text-muted-foreground uppercase">
                平台 MCP ({servers.global.length})
              </h3>
              {platform.length ? (
                <div className="rounded-md border">
                  {platform.map((m) => (
                    <div key={m.id} className="flex items-center gap-3 border-b px-3 py-2.5 last:border-b-0">
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2">
                          <span className={cn('truncate text-sm', !disabledSet.has(m.id) ? 'font-medium' : 'text-muted-foreground')}>
                            {m.name}
                          </span>
                          <Tag>平台</Tag>
                          <span className="font-mono text-[11px] text-muted-foreground">http</span>
                        </div>
                        <p className="mt-0.5 truncate font-mono text-[11px] text-muted-foreground">{m.url}</p>
                      </div>
                      <Switch
                        checked={!disabledSet.has(m.id)}
                        onCheckedChange={(v) => void toggleMcp(m.id, v)}
                      />
                    </div>
                  ))}
                </div>
              ) : (
                <p className="text-xs text-muted-foreground">{keyword ? '没有匹配的 MCP' : '管理员还没有提供共享 MCP'}</p>
              )}
            </section>

            <section className="space-y-2">
              <div className="flex items-end justify-between gap-3">
                <h3 className="font-mono text-[11px] tracking-wider text-muted-foreground uppercase">
                  我的 MCP ({servers.user.length})
                </h3>
                {allowUserMcp && (
                  <Button size="sm" onClick={() => setAdding(true)}>
                    <Plus data-icon="inline-start" />
                    添加 MCP
                  </Button>
                )}
              </div>
              {personal.length ? (
                <div className="rounded-md border">
                  {personal.map((m) => (
                    <div key={m.id} className="flex items-center gap-3 border-b px-3 py-2.5 last:border-b-0">
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2">
                          <span className={cn('truncate text-sm', !disabledSet.has(m.id) ? 'font-medium' : 'text-muted-foreground')}>
                            {m.name}
                          </span>
                          <Tag>个人</Tag>
                          <span className="font-mono text-[11px] text-muted-foreground">http</span>
                        </div>
                        <p className="mt-0.5 truncate font-mono text-[11px] text-muted-foreground">{m.url}</p>
                      </div>
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        aria-label={`删除 ${m.name}`}
                        onClick={async () => {
                          try {
                            await aiApi.deleteUserMcp(m.id)
                            toast.success('MCP 已删除')
                            onChanged()
                          } catch (e) {
                            toast.error((e as Error).message)
                          }
                        }}
                      >
                        <Trash2 className="size-4" />
                      </Button>
                      <Switch
                        checked={!disabledSet.has(m.id)}
                        onCheckedChange={(v) => void toggleMcp(m.id, v)}
                      />
                    </div>
                  ))}
                </div>
              ) : (
                <p className="text-xs text-muted-foreground">
                  {keyword ? '没有匹配的 MCP' : '还没有添加个人 MCP，添加后可在对话中使用自定义远程工具'}
                </p>
              )}
            </section>
          </div>
        )}
      </DialogContent>
    </Dialog>
  )
}
