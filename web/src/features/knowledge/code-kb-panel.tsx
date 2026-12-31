import { useDeferredValue, useEffect, useMemo, useRef, useState, type FormEvent, type ReactNode } from 'react'
import { useQueries, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  AlertCircle,
  Check,
  CheckCircle2,
  ChevronRight,
  Clock,
  Code2,
  Copy,
  Edit3,
  FileCode2,
  GitBranch,
  GitCompare,
  LoaderCircle,
  Plus,
  RefreshCw,
  Save,
  Search,
  Settings2,
  Sparkles,
  Square,
  Trash2,
  Users,
  XCircle,
} from 'lucide-react'
import { toast } from 'sonner'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Field, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Textarea } from '@/components/ui/textarea'
import { highlightCodeLines } from '@/features/ai/components/code-highlight'
import { resolveHighlightLanguage } from '@/features/ai/file-viewer-utils'
import { copyTextToClipboard } from '@/lib/clipboard'
import { cn } from '@/lib/utils'
import { HelpTip } from '@/shared/help-tip'
import { knowledgeApi } from './api'
import { FileIcon, FolderIcon } from './file-icon'
import { MemberEditor } from './member-editor'
import { KnowledgeMarkdown } from './viewer/knowledge-markdown'
import type {
  CodeBm25Hit,
  CodeCallerHit,
  CodeEntryHit,
  CodeGrepMatch,
  CodeSymbolHit,
  CodeTranslationHit,
  CodeTreeEntry,
  CodeWidgetHit,
  GitDiffResult,
  KbBaseView,
  KbCodeGuideRecord,
  KbSpaceView,
} from './types'

const NONE_VAL = '__none__'
const CODE_PAGE_LINES = 400

type CodeSearchMode =
  | 'bm25'
  | 'grep'
  | 'regex'
  | 'symbol'
  | 'hierarchy'
  | 'callers'
  | 'api_links'
  | 'widgets'
  | 'entries'
  | 'i18n'
  | 'diff'

const SEARCH_MODES: Array<{ key: CodeSearchMode; label: string; placeholder: string }> = [
  { key: 'bm25', label: 'BM25 全文', placeholder: '输入标识符、中文文案或关键词…' },
  { key: 'grep', label: '精确扫描', placeholder: '输入源码精确片段…' },
  { key: 'regex', label: '正则扫描', placeholder: '输入正则表达式，例如 setRange\\(.*\\)' },
  { key: 'symbol', label: '符号定义', placeholder: '输入类名、函数名或组件名…' },
  { key: 'hierarchy', label: '类继承树', placeholder: '输入精确类名查看父类与子类…' },
  { key: 'callers', label: '调用与信号槽', placeholder: '输入方法名、槽函数或命令名…' },
  { key: 'api_links', label: '前后端接口', placeholder: '可选：按接口路径或处理器过滤…' },
  { key: 'widgets', label: 'UI 控件', placeholder: '可选：按中英文标签、控件变量或类名过滤…' },
  { key: 'entries', label: '功能入口', placeholder: '可选：按菜单、按钮或路由关键词过滤…' },
  { key: 'i18n', label: '翻译词条', placeholder: '输入中文界面文案或英文原文…' },
  { key: 'diff', label: '版本对比', placeholder: '' },
]

function syncStatusBadge(status: string, stage: string, error: string) {
  switch (status) {
    case 'ready':
      return (
        <Badge variant="secondary" className="gap-1 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300">
          <CheckCircle2 className="size-3" /> 已就绪
        </Badge>
      )
    case 'syncing':
      return (
        <Badge variant="secondary" className="gap-1 bg-blue-500/12 text-blue-700 dark:text-blue-300">
          <LoaderCircle className="size-3 animate-spin" /> {stage || '同步中'}
        </Badge>
      )
    case 'failed':
      return (
        <Badge variant="destructive" className="gap-1" title={error}>
          <XCircle className="size-3" /> 同步失败
        </Badge>
      )
    default:
      return (
        <Badge variant="outline" className="gap-1 text-muted-foreground">
          <Clock className="size-3" /> 待同步
        </Badge>
      )
  }
}

export interface CodeJumpTarget {
  path: string
  lineStart?: number
  lineEnd?: number
  seq: number
}

export function CodeKbPanel({
  kbId,
  base,
  spaces,
  models,
  jumpTarget,
  onDeleted,
  onUpdated,
}: {
  kbId: string
  base: KbBaseView
  spaces: KbSpaceView[]
  models: Array<{
    id: string
    name: string
    model_id: string
    model_type: string
    is_enabled: boolean
  }>
  jumpTarget?: CodeJumpTarget | null
  onDeleted: () => void
  onUpdated: () => void
}) {
  const qc = useQueryClient()
  const canEdit = base.effective_role === 'admin'
  const [activeTab, setActiveTab] = useState<'overview' | 'code' | 'search' | 'settings'>('overview')
  const [codeTarget, setCodeTarget] = useState<CodeJumpTarget | null>(null)
  const [deleteOpen, setDeleteOpen] = useState(false)
  const [syncBusy, setSyncBusy] = useState(false)

  // AI 引导生成弹窗
  const [guideDialogOpen, setGuideDialogOpen] = useState(false)
  const [guideModelId, setGuideModelId] = useState<string>('__default__')
  const [guideFocus, setGuideFocus] = useState('')
  const [startingGuide, setStartingGuide] = useState(false)

  // 概览数据（同步或生成引导期间自动 3s 轮询）
  const overviewQ = useQuery({
    queryKey: ['kb-code-overview', kbId],
    queryFn: () => knowledgeApi.codeOverview(kbId),
    refetchInterval: (q) => {
      const ov = q.state.data
      if (!ov) return false
      if (ov.repo.sync_status === 'syncing' || ov.repo.guide_status === 'generating') {
        return 3_000
      }
      return false
    },
  })

  const overview = overviewQ.data
  const repo = overview?.repo ?? base.code_repo ?? null
  const isSyncing = repo?.sync_status === 'syncing'
  const isGuiding = repo?.guide_status === 'generating'
  const hasIndex = Boolean(repo?.indexed_commit)

  // 外部指定跳转源码文件（例如左侧目录树点击某源码文件）
  useEffect(() => {
    if (jumpTarget?.path) {
      setCodeTarget(jumpTarget)
      setActiveTab('code')
    }
  }, [jumpTarget])

  // 切换 kbId 时重置视图状态
  useEffect(() => {
    setCodeTarget(null)
    setActiveTab('overview')
  }, [kbId])

  // 同步完成后刷新目录树和文件数
  const prevSyncStatusRef = useRef<string | undefined>(undefined)
  useEffect(() => {
    const cur = repo?.sync_status
    if (prevSyncStatusRef.current === 'syncing' && cur === 'ready') {
      toast.success('代码同步与索引构建完成')
      void qc.invalidateQueries({ queryKey: ['kb-tree'] })
      void qc.invalidateQueries({ queryKey: ['kb-base-detail', kbId] })
      void qc.invalidateQueries({ queryKey: ['kb-code-tree', kbId] })
      onUpdated()
    }
    prevSyncStatusRef.current = cur
  }, [repo?.sync_status, kbId, qc, onUpdated])

  const prevGuideStatusRef = useRef<string | undefined>(undefined)
  useEffect(() => {
    const cur = repo?.guide_status
    if (prevGuideStatusRef.current === 'generating' && cur === 'ready') {
      toast.success('仓库 AI 引导已生成')
      void qc.invalidateQueries({ queryKey: ['kb-code-guide', kbId] })
    }
    prevGuideStatusRef.current = cur
  }, [repo?.guide_status, kbId, qc])

  const handleJumpToCode = (path: string, lineStart?: number, lineEnd?: number) => {
    setCodeTarget({ path, lineStart, lineEnd: lineEnd ?? lineStart, seq: Date.now() })
    setActiveTab('code')
  }

  const handleSync = async () => {
    setSyncBusy(true)
    try {
      await knowledgeApi.codeSync(kbId)
      toast.success('已开始后台同步与并行索引')
      void qc.invalidateQueries({ queryKey: ['kb-code-overview', kbId] })
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setSyncBusy(false)
    }
  }

  const handleCancelSync = async () => {
    try {
      await knowledgeApi.codeSyncCancel(kbId)
      toast.info('已请求取消同步')
      void qc.invalidateQueries({ queryKey: ['kb-code-overview', kbId] })
    } catch (err) {
      toast.error((err as Error).message)
    }
  }

  const handleStartGuide = async (e: FormEvent) => {
    e.preventDefault()
    setStartingGuide(true)
    try {
      await knowledgeApi.codeGuideGenerate(kbId, {
        model_id: guideModelId === '__default__' ? undefined : guideModelId,
        focus: guideFocus.trim() || undefined,
      })
      toast.success('已启动 AI 引导生成任务')
      setGuideDialogOpen(false)
      void qc.invalidateQueries({ queryKey: ['kb-code-overview', kbId] })
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setStartingGuide(false)
    }
  }

  const handleCancelGuide = async () => {
    try {
      await knowledgeApi.codeGuideCancel(kbId)
      toast.info('已停止 AI 引导生成')
      void qc.invalidateQueries({ queryKey: ['kb-code-overview', kbId] })
    } catch (err) {
      toast.error((err as Error).message)
    }
  }

  const shortCommit = repo?.indexed_commit ? repo.indexed_commit.slice(0, 8) : ''
  const chatModels = useMemo(
    () => models.filter((m) => m.is_enabled && (!m.model_type || m.model_type === 'chat')),
    [models],
  )

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden" data-testid="code-kb-panel">
      {/* 顶部栏 */}
      <header className="flex flex-wrap items-center justify-between gap-3 border-b px-5 py-3">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <Code2 className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" />
            <h2 className="truncate text-base font-semibold">{base.name}</h2>
            {repo?.branch && (
              <Badge variant="outline" className="gap-1 font-mono text-[11px] font-normal">
                <GitBranch className="size-3" />
                {repo.branch}
                {shortCommit && <span className="text-muted-foreground">@{shortCommit}</span>}
              </Badge>
            )}
            {repo && syncStatusBadge(repo.sync_status, repo.sync_stage, repo.sync_error)}
            {repo?.linked_project_name && (
              <Badge variant="secondary" className="text-[11px] font-normal">
                关联项目：{repo.linked_project_name}
              </Badge>
            )}
          </div>
          {repo?.repo_url && (
            <p className="mt-0.5 truncate font-mono text-[11.5px] text-muted-foreground" title={repo.repo_url}>
              {repo.repo_url}
              {repo.subpath ? ` · 子目录 /${repo.subpath}` : ''}
            </p>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-2">
          {canEdit &&
            (isSyncing ? (
              <Button size="sm" variant="outline" onClick={handleCancelSync} data-testid="code-kb-cancel-sync-btn">
                <Square className="size-3.5" /> 取消同步
              </Button>
            ) : (
              <Button
                size="sm"
                onClick={handleSync}
                disabled={syncBusy}
                data-testid="code-kb-sync-btn"
              >
                {syncBusy ? (
                  <LoaderCircle className="size-3.5 animate-spin" />
                ) : (
                  <RefreshCw className="size-3.5" />
                )}
                同步代码
              </Button>
            ))}
          {canEdit && (
            <Button
              size="sm"
              variant="ghost"
              className="text-muted-foreground hover:text-destructive"
              onClick={() => setDeleteOpen(true)}
            >
              <Trash2 className="size-3.5" />
            </Button>
          )}
        </div>
      </header>

      {repo?.sync_status === 'failed' && repo.sync_error && (
        <div className="flex items-center gap-2 border-b bg-destructive/8 px-5 py-2 text-xs text-destructive">
          <AlertCircle className="size-3.5 shrink-0" />
          <span className="truncate" title={repo.sync_error}>
            上次同步失败：{repo.sync_error}
          </span>
        </div>
      )}

      {/* 四大功能标签页 */}
      <Tabs
        value={activeTab}
        onValueChange={(v) => setActiveTab(v as typeof activeTab)}
        className="flex min-h-0 flex-1 flex-col overflow-hidden"
      >
        <div className="border-b px-5 pt-2.5 pb-0">
          <TabsList className="w-fit">
            <TabsTrigger value="overview" className="gap-1.5 text-xs" data-testid="code-kb-tab-overview">
              <Sparkles className="size-3.5" /> 概况与 AI 引导
            </TabsTrigger>
            <TabsTrigger value="code" className="gap-1.5 text-xs" data-testid="code-kb-tab-code">
              <FileCode2 className="size-3.5" /> 代码浏览
            </TabsTrigger>
            <TabsTrigger value="search" className="gap-1.5 text-xs" data-testid="code-kb-tab-search">
              <Search className="size-3.5" /> 检索与对比
            </TabsTrigger>
            <TabsTrigger value="settings" className="gap-1.5 text-xs" data-testid="code-kb-tab-settings">
              <Settings2 className="size-3.5" /> 设置与成员
            </TabsTrigger>
          </TabsList>
        </div>

        <TabsContent value="overview" className="mt-0 flex min-h-0 flex-1 flex-col overflow-hidden">
          <CodeOverviewAndGuidesTab
            kbId={kbId}
            canEdit={canEdit}
            overview={overview}
            loading={overviewQ.isPending}
            isGuiding={isGuiding}
            hasIndex={hasIndex}
            onOpenGenerateDialog={() => {
              setGuideFocus(repo?.guide_focus || '')
              setGuideModelId(repo?.guide_model_id || '__default__')
              setGuideDialogOpen(true)
            }}
            onCancelGuide={handleCancelGuide}
            onTriggerSync={handleSync}
          />
        </TabsContent>

        <TabsContent value="code" className="mt-0 flex min-h-0 flex-1 overflow-hidden">
          <CodeBrowserTab kbId={kbId} hasIndex={hasIndex} target={codeTarget} />
        </TabsContent>

        <TabsContent value="search" className="mt-0 flex min-h-0 flex-1 flex-col overflow-hidden">
          <CodeSearchAndDiffTab kbId={kbId} hasIndex={hasIndex} onJumpToCode={handleJumpToCode} />
        </TabsContent>

        <TabsContent value="settings" className="mt-0 flex min-h-0 flex-1 flex-col overflow-auto px-5 py-4 pb-16">
          <CodeSettingsAndMembersTab
            kbId={kbId}
            base={base}
            repo={repo}
            spaces={spaces}
            canEdit={canEdit}
            onUpdated={onUpdated}
          />
        </TabsContent>
      </Tabs>

      {/* AI 引导生成弹窗 */}
      <Dialog open={guideDialogOpen} onOpenChange={setGuideDialogOpen}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle className="flex items-center gap-1.5">
              生成 / 刷新 AI 引导
              <HelpTip content="由只读勘察代理结合静态索引生成精简仓库总览与模块导航，手工编辑的导览会被自动保留。" />
            </DialogTitle>
          </DialogHeader>
          <form onSubmit={handleStartGuide} className="flex flex-col gap-4">
            <Field>
              <FieldLabel>勘察模型</FieldLabel>
              <Select value={guideModelId} onValueChange={setGuideModelId}>
                <SelectTrigger className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__default__">使用平台默认对话模型</SelectItem>
                  {chatModels.map((m) => (
                    <SelectItem key={m.id} value={m.id}>
                      {m.name} ({m.model_id})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
            <Field>
              <FieldLabel>关注重点（可选）</FieldLabel>
              <Textarea
                rows={3}
                value={guideFocus}
                onChange={(e) => setGuideFocus(e.target.value)}
                placeholder="例如：重点梳理网格剖分、求解器配置弹窗与异常提示对应的模块路径…"
              />
            </Field>
            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setGuideDialogOpen(false)}>
                取消
              </Button>
              <Button type="submit" disabled={startingGuide}>
                {startingGuide && <LoaderCircle className="size-3.5 animate-spin" />}
                开始生成
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>

      {/* 删除确认弹窗 */}
      <AlertDialog open={deleteOpen} onOpenChange={setDeleteOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>确认删除代码知识库「{base.name}」？</AlertDialogTitle>
            <AlertDialogDescription>
              将删除该代码知识库的配置、静态索引与 AI 引导文档（不影响远端 Git 仓库）。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <AlertDialogAction
              className="bg-destructive text-destructive-foreground hover:bg-destructive/90"
              onClick={async () => {
                try {
                  await knowledgeApi.deleteBase(kbId)
                  toast.success('代码知识库已删除')
                  onDeleted()
                } catch (err) {
                  toast.error((err as Error).message)
                }
              }}
            >
              确认删除
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  )
}

// ============================================================================
// Tab 1: 概况与 AI 引导
// ============================================================================

function CodeOverviewAndGuidesTab({
  kbId,
  canEdit,
  overview,
  loading,
  isGuiding,
  hasIndex,
  onOpenGenerateDialog,
  onCancelGuide,
  onTriggerSync,
}: {
  kbId: string
  canEdit: boolean
  overview?: Awaited<ReturnType<typeof knowledgeApi.codeOverview>>
  loading: boolean
  isGuiding: boolean
  hasIndex: boolean
  onOpenGenerateDialog: () => void
  onCancelGuide: () => void
  onTriggerSync: () => void
}) {
  const qc = useQueryClient()
  const [selectedSlug, setSelectedSlug] = useState<string>('overview')
  const [editing, setEditing] = useState(false)
  const [editTitle, setEditTitle] = useState('')
  const [editScope, setEditScope] = useState('')
  const [editContent, setEditContent] = useState('')
  const [saving, setSaving] = useState(false)

  // 新建子导览弹窗
  const [newGuideOpen, setNewGuideOpen] = useState(false)
  const [newSlug, setNewSlug] = useState('')
  const [newTitle, setNewTitle] = useState('')
  const [newScope, setNewScope] = useState('')

  const guideQ = useQuery({
    queryKey: ['kb-code-guide', kbId, selectedSlug],
    queryFn: async (): Promise<KbCodeGuideRecord | null> => {
      if (selectedSlug === 'overview' && overview?.overview_guide) {
        return overview.overview_guide
      }
      try {
        return await knowledgeApi.codeGetGuide(kbId, selectedSlug)
      } catch {
        return null
      }
    },
    enabled: Boolean(overview),
  })

  const currentGuide =
    selectedSlug === 'overview' ? (guideQ.data ?? overview?.overview_guide ?? null) : (guideQ.data ?? null)

  useEffect(() => {
    setEditing(false)
  }, [kbId, selectedSlug])

  if (loading && !overview) {
    return (
      <div className="flex flex-1 items-center justify-center gap-2 text-xs text-muted-foreground">
        <LoaderCircle className="size-4 animate-spin" /> 加载代码库概览…
      </div>
    )
  }

  const stats = overview?.repo.index_stats
  const langs = Object.entries(stats?.languages || {})
    .sort((a, b) => b[1].lines - a[1].lines)
    .slice(0, 8)
  const guides = overview?.guides || []
  const drift = overview?.drift_changed_files

  const beginEdit = () => {
    setEditTitle(currentGuide?.title || (selectedSlug === 'overview' ? '仓库总导览' : selectedSlug))
    setEditScope(currentGuide?.scope_path || '')
    setEditContent(currentGuide?.content || '')
    setEditing(true)
  }

  const handleSaveGuide = async () => {
    if (!editContent.trim()) {
      toast.warning('导览内容不能为空')
      return
    }
    setSaving(true)
    try {
      await knowledgeApi.codeUpsertGuide(kbId, selectedSlug, {
        title: editTitle.trim() || selectedSlug,
        scope_path: editScope.trim(),
        content: editContent,
      })
      toast.success('导览已保存')
      setEditing(false)
      void qc.invalidateQueries({ queryKey: ['kb-code-overview', kbId] })
      void qc.invalidateQueries({ queryKey: ['kb-code-guide', kbId, selectedSlug] })
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setSaving(false)
    }
  }

  const handleCreateSubGuide = async (e: FormEvent) => {
    e.preventDefault()
    const cleanSlug = newSlug
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9_-]+/g, '-')
      .replace(/^-+|-+$/g, '')
    if (!cleanSlug) {
      toast.warning('请输入合法的英文标识符（slug）')
      return
    }
    try {
      await knowledgeApi.codeUpsertGuide(kbId, cleanSlug, {
        title: newTitle.trim() || cleanSlug,
        scope_path: newScope.trim(),
        content: `# ${newTitle.trim() || cleanSlug}\n\n`,
      })
      setNewGuideOpen(false)
      setNewSlug('')
      setNewTitle('')
      setNewScope('')
      setSelectedSlug(cleanSlug)
      void qc.invalidateQueries({ queryKey: ['kb-code-overview', kbId] })
      void qc.invalidateQueries({ queryKey: ['kb-code-guide', kbId, cleanSlug] })
    } catch (err) {
      toast.error((err as Error).message)
    }
  }

  const handleDeleteGuide = async (slug: string) => {
    try {
      await knowledgeApi.codeDeleteGuide(kbId, slug)
      toast.success('已删除导览')
      if (selectedSlug === slug) setSelectedSlug('overview')
      void qc.invalidateQueries({ queryKey: ['kb-code-overview', kbId] })
      void qc.invalidateQueries({ queryKey: ['kb-code-guide', kbId, slug] })
    } catch (err) {
      toast.error((err as Error).message)
    }
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      {/* 静态索引统计条 */}
      <div className="flex flex-wrap items-center justify-between gap-3 border-b bg-muted/20 px-5 py-3">
        {hasIndex && stats ? (
          <div className="flex flex-wrap items-center gap-x-5 gap-y-1.5 text-xs">
            <StatPill label="文件" value={stats.files} />
            <StatPill label="代码行" value={stats.lines} />
            <StatPill label="符号" value={stats.symbols} />
            <StatPill label="UI 控件" value={stats.ui_widgets} />
            <StatPill label="翻译词条" value={stats.translations} />
            <StatPill label="入口/路由" value={stats.entry_candidates + stats.api_routes} />
            {langs.length > 0 && (
              <div className="flex flex-wrap items-center gap-1 border-l pl-4">
                {langs.map(([lang, st]) => (
                  <span
                    key={lang}
                    className="rounded bg-background px-1.5 py-0.5 font-mono text-[10.5px] text-muted-foreground ring-1 ring-border/70"
                  >
                    {lang} {st.files}
                  </span>
                ))}
              </div>
            )}
          </div>
        ) : (
          <div className="flex items-center gap-2 text-xs text-muted-foreground">
            <span>尚未拉取代码与构建索引</span>
            {canEdit && (
              <Button size="xs" onClick={onTriggerSync}>
                立即同步
              </Button>
            )}
          </div>
        )}

        <div className="flex shrink-0 items-center gap-2">
          {typeof drift === 'number' && drift > 0 && (
            <Badge variant="outline" className="border-amber-500/40 bg-amber-500/10 text-[11px] text-amber-700 dark:text-amber-300">
              距上次引导变更 {drift} 个文件
            </Badge>
          )}
          {canEdit &&
            (isGuiding ? (
              <Button size="xs" variant="outline" onClick={onCancelGuide}>
                <LoaderCircle className="size-3 animate-spin" />
                生成 AI 引导中 · 停止
              </Button>
            ) : (
              <Button
                size="xs"
                variant="outline"
                disabled={!hasIndex}
                onClick={onOpenGenerateDialog}
                data-testid="code-kb-generate-guide-btn"
              >
                <Sparkles className="size-3" />
                {overview?.overview_guide ? '刷新 AI 引导' : '一键生成 AI 引导'}
              </Button>
            ))}
        </div>
      </div>

      {overview?.repo.guide_status === 'failed' && overview.repo.guide_error && (
        <div className="flex items-center gap-2 border-b bg-destructive/8 px-5 py-1.5 text-xs text-destructive">
          <AlertCircle className="size-3.5 shrink-0" />
          <span className="truncate">AI 引导生成失败：{overview.repo.guide_error}</span>
        </div>
      )}

      {/* AI 引导主区：左侧导览列表 + 右侧 Markdown 预览/编辑 */}
      <div className="flex min-h-0 flex-1 overflow-hidden">
        <aside className="flex w-56 shrink-0 flex-col border-r bg-muted/15">
          <div className="flex items-center justify-between border-b px-3 py-2">
            <span className="flex items-center gap-1 text-xs font-medium text-muted-foreground">
              导览目录
              <HelpTip content="AI 进入代码库时先读总览，超大仓再按需加载对应模块子导览。" />
            </span>
            {canEdit && (
              <Button
                size="icon-xs"
                variant="ghost"
                title="新建模块子导览"
                onClick={() => setNewGuideOpen(true)}
              >
                <Plus className="size-3.5" />
              </Button>
            )}
          </div>
          <div className="min-h-0 flex-1 space-y-0.5 overflow-auto p-1.5">
            <button
              type="button"
              onClick={() => setSelectedSlug('overview')}
              className={cn(
                'flex w-full items-center justify-between gap-2 rounded-md px-2.5 py-1.5 text-left text-xs transition-colors hover:bg-muted/70',
                selectedSlug === 'overview' && 'bg-primary/10 font-medium text-primary',
              )}
            >
              <span className="truncate">总导览 (OVERVIEW)</span>
              {overview?.overview_guide && (
                <span className="shrink-0 font-mono text-[10px] text-muted-foreground">
                  {overview.overview_guide.source === 'manual' ? '手工' : 'AI'}
                </span>
              )}
            </button>
            {guides
              .filter((g) => g.slug !== 'overview')
              .map((g) => (
                <button
                  key={g.slug}
                  type="button"
                  onClick={() => setSelectedSlug(g.slug)}
                  className={cn(
                    'flex w-full items-center justify-between gap-2 rounded-md px-2.5 py-1.5 text-left text-xs transition-colors hover:bg-muted/70',
                    selectedSlug === g.slug && 'bg-primary/10 font-medium text-primary',
                  )}
                >
                  <span className="min-w-0 flex-1 truncate" title={g.scope_path || g.title}>
                    {g.title}
                  </span>
                  <span className="shrink-0 font-mono text-[10px] text-muted-foreground">
                    {g.source === 'manual' ? '手工' : 'AI'}
                  </span>
                </button>
              ))}
          </div>
        </aside>

        <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
          <div className="flex items-center justify-between gap-2 border-b px-4 py-2">
            <div className="flex min-w-0 items-center gap-2">
              <span className="truncate text-sm font-medium">
                {currentGuide?.title || (selectedSlug === 'overview' ? '仓库总导览' : selectedSlug)}
              </span>
              {currentGuide?.scope_path && (
                <Badge variant="outline" className="font-mono text-[10.5px] font-normal">
                  {currentGuide.scope_path}
                </Badge>
              )}
              {currentGuide && (
                <Badge variant="secondary" className="text-[10.5px] font-normal">
                  {currentGuide.source === 'manual' ? '管理员维护' : 'AI 生成'}
                </Badge>
              )}
            </div>
            {canEdit && (
              <div className="flex shrink-0 items-center gap-1.5">
                {editing ? (
                  <>
                    <Button size="xs" variant="outline" onClick={() => setEditing(false)}>
                      取消
                    </Button>
                    <Button size="xs" onClick={handleSaveGuide} disabled={saving}>
                      {saving ? <LoaderCircle className="size-3 animate-spin" /> : <Save className="size-3" />}
                      保存
                    </Button>
                  </>
                ) : (
                  <>
                    <Button size="xs" variant="outline" onClick={beginEdit}>
                      <Edit3 className="size-3" /> {currentGuide ? '编辑' : '手工编写'}
                    </Button>
                    {currentGuide && selectedSlug !== 'overview' && (
                      <Button
                        size="xs"
                        variant="ghost"
                        className="text-muted-foreground hover:text-destructive"
                        onClick={() => void handleDeleteGuide(selectedSlug)}
                      >
                        <Trash2 className="size-3" />
                      </Button>
                    )}
                  </>
                )}
              </div>
            )}
          </div>

          <div className="min-h-0 flex-1 overflow-auto p-5">
            {editing ? (
              <div className="flex h-full flex-col gap-3">
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <Input
                    value={editTitle}
                    onChange={(e) => setEditTitle(e.target.value)}
                    placeholder="导览标题"
                    className="h-8 text-xs"
                  />
                  <Input
                    value={editScope}
                    onChange={(e) => setEditScope(e.target.value)}
                    placeholder="对应目录范围（可选，如 src/mesh）"
                    className="h-8 font-mono text-xs"
                  />
                </div>
                <Textarea
                  value={editContent}
                  onChange={(e) => setEditContent(e.target.value)}
                  className="min-h-[360px] flex-1 font-mono text-xs leading-relaxed"
                  placeholder="编写 Markdown 格式的仓库架构、模块职责与业务入口导览…"
                />
              </div>
            ) : currentGuide ? (
              <div className="prose prose-sm max-w-4xl dark:prose-invert">
                <KnowledgeMarkdown content={currentGuide.content} docId={`code-guide:${kbId}:${selectedSlug}`} />
              </div>
            ) : (
              <div className="flex max-w-3xl flex-col gap-4">
                <div className="rounded-xl border border-dashed p-5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-sm font-medium">尚未生成仓库 AI 引导</span>
                    {canEdit && hasIndex && (
                      <div className="flex items-center gap-2">
                        <Button size="xs" onClick={onOpenGenerateDialog}>
                          <Sparkles className="size-3" /> 一键生成 AI 引导
                        </Button>
                        <Button size="xs" variant="outline" onClick={beginEdit}>
                          手工编写
                        </Button>
                      </div>
                    )}
                  </div>
                  {overview?.builtin_stack_hint && (
                    <div className="mt-4 border-t pt-3 text-xs leading-relaxed text-muted-foreground">
                      <div className="mb-1.5 font-medium text-foreground/85">当前可用内置查码策略（零等待即刻生效）</div>
                      <KnowledgeMarkdown
                        content={overview.builtin_stack_hint}
                        docId={`code-hint:${kbId}`}
                      />
                    </div>
                  )}
                </div>
              </div>
            )}
          </div>
        </div>
      </div>

      {/* 新建模块子导览弹窗 */}
      <Dialog open={newGuideOpen} onOpenChange={setNewGuideOpen}>
        <DialogContent className="sm:max-w-sm">
          <DialogHeader>
            <DialogTitle>新建模块子导览</DialogTitle>
          </DialogHeader>
          <form onSubmit={handleCreateSubGuide} className="flex flex-col gap-3">
            <Field>
              <FieldLabel>标识 (slug)</FieldLabel>
              <Input
                required
                value={newSlug}
                onChange={(e) => setNewSlug(e.target.value)}
                placeholder="例如：mesh-module"
                className="font-mono text-xs"
              />
            </Field>
            <Field>
              <FieldLabel>标题</FieldLabel>
              <Input
                value={newTitle}
                onChange={(e) => setNewTitle(e.target.value)}
                placeholder="例如：网格剖分模块导览"
              />
            </Field>
            <Field>
              <FieldLabel>目录范围（可选）</FieldLabel>
              <Input
                value={newScope}
                onChange={(e) => setNewScope(e.target.value)}
                placeholder="例如：src/mesh"
                className="font-mono text-xs"
              />
            </Field>
            <div className="flex justify-end gap-2 pt-1">
              <Button type="button" variant="outline" size="sm" onClick={() => setNewGuideOpen(false)}>
                取消
              </Button>
              <Button type="submit" size="sm">
                创建
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  )
}

function StatPill({ label, value }: { label: string; value: number }) {
  return (
    <div className="flex items-baseline gap-1.5">
      <span className="text-muted-foreground">{label}</span>
      <span className="font-mono text-sm font-semibold tabular-nums text-foreground">
        {value.toLocaleString()}
      </span>
    </div>
  )
}

// ============================================================================
// Tab 2: 代码目录浏览 + 源码高亮预览
// ============================================================================

function CodeBrowserTab({
  kbId,
  hasIndex,
  target,
}: {
  kbId: string
  hasIndex: boolean
  target: CodeJumpTarget | null
}) {
  const [filter, setFilter] = useState('')
  const deferredFilter = useDeferredValue(filter)
  const trimmedFilter = deferredFilter.trim()
  const [expandedDirs, setExpandedDirs] = useState<string[]>([])
  const [selectedPath, setSelectedPath] = useState<string>('')
  const [highlightRange, setHighlightRange] = useState<{ start?: number; end?: number; seq: number }>({ seq: 0 })
  const [lineWindow, setLineWindow] = useState<{ start: number; end: number }>({
    start: 1,
    end: CODE_PAGE_LINES,
  })
  const [copied, setCopied] = useState(false)
  const codeScrollRef = useRef<HTMLDivElement>(null)

  // 响应外部跳转（左侧目录树 / 检索命中）
  useEffect(() => {
    if (!target?.path) return
    setSelectedPath(target.path)
    const start =
      target.lineStart && target.lineStart > CODE_PAGE_LINES - 60
        ? Math.max(1, target.lineStart - 80)
        : 1
    setLineWindow({ start, end: start + CODE_PAGE_LINES - 1 })
    setHighlightRange({ start: target.lineStart, end: target.lineEnd ?? target.lineStart, seq: target.seq })
    // 自动展开祖先目录
    const parts = target.path.split('/').slice(0, -1)
    if (parts.length > 0) {
      const ancestors: string[] = []
      for (let i = 0; i < parts.length; i += 1) {
        ancestors.push(parts.slice(0, i + 1).join('/'))
      }
      setExpandedDirs((prev) => Array.from(new Set([...prev, ...ancestors])))
    }
  }, [target])

  const dirsToLoad = useMemo(
    () => (hasIndex && !trimmedFilter ? ['', ...expandedDirs] : []),
    [hasIndex, trimmedFilter, expandedDirs],
  )
  const dirQueries = useQueries({
    queries: dirsToLoad.map((d) => ({
      queryKey: ['kb-code-tree', kbId, d],
      queryFn: () => knowledgeApi.codeTree(kbId, d),
      staleTime: 20_000,
    })),
  })
  const entriesByDir = useMemo(() => {
    const map = new Map<string, CodeTreeEntry[]>()
    dirsToLoad.forEach((d, idx) => {
      const data = dirQueries[idx]?.data
      if (data) map.set(d, data)
    })
    return map
  }, [dirsToLoad, dirQueries])

  const filesSearchQ = useQuery({
    queryKey: ['kb-code-files-browser', kbId, trimmedFilter],
    queryFn: () => knowledgeApi.codeFiles(kbId, { q: trimmedFilter, limit: 150 }),
    enabled: hasIndex && Boolean(trimmedFilter),
    staleTime: 15_000,
  })

  const fileQ = useQuery({
    queryKey: ['kb-code-file', kbId, selectedPath, lineWindow.start, lineWindow.end],
    queryFn: () =>
      knowledgeApi.codeReadFile(kbId, selectedPath, {
        startLine: lineWindow.start,
        endLine: lineWindow.end,
        maxLines: lineWindow.end - lineWindow.start + 1,
      }),
    enabled: hasIndex && Boolean(selectedPath),
    staleTime: 30_000,
  })

  const fileData = fileQ.data
  const rawLines = useMemo(
    () => (fileData ? fileData.content.replace(/\r\n/g, '\n').split('\n') : []),
    [fileData],
  )
  const [highlighted, setHighlighted] = useState<string[] | null>(null)
  const hlLang = useMemo(
    () => (selectedPath ? resolveHighlightLanguage(selectedPath) : null),
    [selectedPath],
  )

  useEffect(() => {
    let cancelled = false
    setHighlighted(null)
    if (!fileData?.content || !hlLang) return
    void highlightCodeLines(fileData.content, hlLang).then((lines) => {
      if (!cancelled) setHighlighted(lines)
    })
    return () => {
      cancelled = true
    }
  }, [fileData?.content, hlLang])

  useEffect(() => {
    if (!highlightRange.start || !fileData) return
    const raf = requestAnimationFrame(() => {
      const row = codeScrollRef.current?.querySelector<HTMLElement>(
        `[data-code-line="${highlightRange.start}"]`,
      )
      row?.scrollIntoView({ behavior: 'smooth', block: 'center' })
    })
    return () => cancelAnimationFrame(raf)
  }, [highlightRange, fileData])

  const openFile = (path: string, lineStart?: number, lineEnd?: number) => {
    setSelectedPath(path)
    const start = lineStart && lineStart > CODE_PAGE_LINES - 60 ? Math.max(1, lineStart - 80) : 1
    setLineWindow({ start, end: start + CODE_PAGE_LINES - 1 })
    setHighlightRange({ start: lineStart, end: lineEnd ?? lineStart, seq: Date.now() })
  }

  const toggleDir = (path: string) => {
    setExpandedDirs((prev) =>
      prev.includes(path) ? prev.filter((d) => d !== path) : [...prev, path],
    )
  }

  const expandedSet = useMemo(() => new Set(expandedDirs), [expandedDirs])

  const renderDir = (dir: string, depth: number): ReactNode => {
    const items = entriesByDir.get(dir)
    if (!items) return null
    return items.map((item) => {
      if (item.kind === 'dir') {
        const isOpen = expandedSet.has(item.path)
        return (
          <div key={`d:${item.path}`}>
            <button
              type="button"
              onClick={() => toggleDir(item.path)}
              style={{ paddingLeft: 8 + depth * 14 }}
              className="flex h-7 w-full items-center gap-1.5 rounded-md pr-2 text-left text-xs hover:bg-muted/70"
            >
              <ChevronRight className={cn('size-3 shrink-0 text-muted-foreground transition-transform', isOpen && 'rotate-90')} />
              <FolderIcon name={item.name} open={isOpen} className="size-3.5 shrink-0" />
              <span className="min-w-0 flex-1 truncate">{item.name}</span>
              <span className="shrink-0 font-mono text-[10px] tabular-nums text-muted-foreground">
                {item.file_count}
              </span>
            </button>
            {isOpen && renderDir(item.path, depth + 1)}
          </div>
        )
      }
      const active = selectedPath === item.path
      return (
        <button
          key={`f:${item.path}`}
          type="button"
          onClick={() => openFile(item.path)}
          style={{ paddingLeft: 22 + depth * 14 }}
          className={cn(
            'flex h-7 w-full items-center gap-1.5 rounded-md pr-2 text-left text-xs hover:bg-muted/70',
            active && 'bg-primary/10 font-medium text-primary',
          )}
        >
          <FileIcon fileName={item.name} className="size-3.5 shrink-0" />
          <span className="min-w-0 flex-1 truncate" title={item.path}>
            {item.name}
          </span>
        </button>
      )
    })
  }

  if (!hasIndex) {
    return (
      <div className="flex flex-1 items-center justify-center text-xs text-muted-foreground">
        尚未同步代码，请先点击右上角「同步代码」。
      </div>
    )
  }

  return (
    <div className="flex min-h-0 flex-1 overflow-hidden">
      {/* 左侧代码树 */}
      <aside className="flex w-64 shrink-0 flex-col border-r bg-muted/10">
        <div className="border-b p-2">
          <div className="relative">
            <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
            <Input
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              placeholder="筛选文件路径…"
              className="h-7 pl-7 text-xs"
            />
          </div>
        </div>
        <div className="min-h-0 flex-1 overflow-auto p-1.5">
          {trimmedFilter ? (
            filesSearchQ.isPending ? (
              <div className="flex items-center justify-center gap-1.5 py-6 text-xs text-muted-foreground">
                <LoaderCircle className="size-3.5 animate-spin" /> 搜索中…
              </div>
            ) : (filesSearchQ.data?.items.length ?? 0) === 0 ? (
              <p className="py-6 text-center text-xs text-muted-foreground">无匹配文件</p>
            ) : (
              filesSearchQ.data!.items.map((f) => (
                <button
                  key={f.path}
                  type="button"
                  onClick={() => openFile(f.path)}
                  className={cn(
                    'flex h-7 w-full items-center gap-1.5 rounded-md px-2 text-left text-xs hover:bg-muted/70',
                    selectedPath === f.path && 'bg-primary/10 font-medium text-primary',
                  )}
                >
                  <FileIcon fileName={f.path.split('/').pop() || f.path} className="size-3.5 shrink-0" />
                  <span className="min-w-0 flex-1 truncate font-mono text-[11.5px]" title={f.path}>
                    {f.path}
                  </span>
                </button>
              ))
            )
          ) : (
            renderDir('', 0)
          )}
        </div>
      </aside>

      {/* 右侧源码区 */}
      <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
        {!selectedPath ? (
          <div className="flex flex-1 items-center justify-center text-xs text-muted-foreground">
            从左侧选择源码文件查看内容与符号大纲
          </div>
        ) : (
          <>
            <div className="flex flex-wrap items-center justify-between gap-2 border-b px-4 py-2">
              <div className="flex min-w-0 items-center gap-2">
                <FileIcon fileName={selectedPath.split('/').pop() || selectedPath} className="size-3.5 shrink-0" />
                <span className="truncate font-mono text-xs font-medium">{selectedPath}</span>
                {fileData && (
                  <span className="shrink-0 font-mono text-[11px] text-muted-foreground">
                    L{fileData.start_line}-L{fileData.end_line} / {fileData.total_lines} 行
                  </span>
                )}
              </div>
              <div className="flex shrink-0 items-center gap-1.5">
                {fileData && fileData.start_line > 1 && (
                  <Button
                    size="xs"
                    variant="outline"
                    onClick={() =>
                      setLineWindow((w) => ({
                        start: Math.max(1, w.start - CODE_PAGE_LINES),
                        end: w.end,
                      }))
                    }
                  >
                    向上加载
                  </Button>
                )}
                {fileData && fileData.end_line < fileData.total_lines && (
                  <Button
                    size="xs"
                    variant="outline"
                    onClick={() =>
                      setLineWindow((w) => ({
                        start: w.start,
                        end: Math.min(fileData.total_lines, w.end + CODE_PAGE_LINES),
                      }))
                    }
                  >
                    向下加载
                  </Button>
                )}
                {fileData && (
                  <Button
                    size="xs"
                    variant="ghost"
                    onClick={async () => {
                      await copyTextToClipboard(fileData.content)
                      setCopied(true)
                      setTimeout(() => setCopied(false), 1400)
                    }}
                  >
                    {copied ? <Check className="size-3.5 text-emerald-500" /> : <Copy className="size-3.5" />}
                  </Button>
                )}
              </div>
            </div>

            {/* 符号大纲条 */}
            {fileData && fileData.symbols.length > 0 && (
              <div className="flex items-center gap-1.5 overflow-x-auto border-b bg-muted/20 px-4 py-1.5">
                <span className="shrink-0 text-[11px] text-muted-foreground">符号：</span>
                {fileData.symbols.slice(0, 40).map((s, idx) => (
                  <button
                    key={`${s.qualified_name}-${s.line_start}-${idx}`}
                    type="button"
                    onClick={() => openFile(selectedPath, s.line_start, s.line_end)}
                    className="shrink-0 rounded border bg-background px-1.5 py-0.5 font-mono text-[11px] text-foreground/85 transition-colors hover:border-primary/40 hover:text-primary"
                    title={`${s.kind} ${s.qualified_name} (L${s.line_start})`}
                  >
                    {s.name}
                    <span className="ml-1 text-[10px] text-muted-foreground">:{s.line_start}</span>
                  </button>
                ))}
              </div>
            )}

            <div ref={codeScrollRef} className="min-h-0 flex-1 overflow-auto bg-background">
              {fileQ.isPending ? (
                <div className="flex h-full items-center justify-center gap-2 text-xs text-muted-foreground">
                  <LoaderCircle className="size-4 animate-spin" /> 加载源码…
                </div>
              ) : fileQ.isError ? (
                <div className="p-6 text-xs text-destructive">{(fileQ.error as Error).message}</div>
              ) : fileData ? (
                <table className="w-full border-collapse font-mono text-[12.5px] leading-[1.65]">
                  <tbody>
                    {rawLines.map((line, i) => {
                      const lineNo = fileData.start_line + i
                      const isHl =
                        typeof highlightRange.start === 'number' &&
                        lineNo >= highlightRange.start &&
                        lineNo <= (highlightRange.end ?? highlightRange.start)
                      const html = highlighted && highlighted.length === rawLines.length ? highlighted[i] : null
                      return (
                        <tr
                          key={lineNo}
                          data-code-line={lineNo}
                          className={cn(
                            'hover:bg-muted/35',
                            isHl && 'bg-amber-400/15 hover:bg-amber-400/20',
                          )}
                        >
                          <td
                            className={cn(
                              'w-12 select-none pr-3 pl-2.5 text-right align-top text-[11.5px] tabular-nums text-muted-foreground/55',
                              isHl && 'border-l-2 border-amber-500 font-medium text-amber-700 dark:text-amber-300',
                            )}
                          >
                            {lineNo}
                          </td>
                          <td className="fv-code pr-4 pl-2 align-top whitespace-pre text-foreground/92">
                            {html !== null ? <span dangerouslySetInnerHTML={{ __html: html || ' ' }} /> : line || ' '}
                          </td>
                        </tr>
                      )
                    })}
                  </tbody>
                </table>
              ) : null}
            </div>
          </>
        )}
      </div>
    </div>
  )
}

// ============================================================================
// Tab 3: 多维代码检索与任意版本 Diff
// ============================================================================

function CodeSearchAndDiffTab({
  kbId,
  hasIndex,
  onJumpToCode,
}: {
  kbId: string
  hasIndex: boolean
  onJumpToCode: (path: string, lineStart?: number, lineEnd?: number) => void
}) {
  const [mode, setMode] = useState<CodeSearchMode>('bm25')
  const [query, setQuery] = useState('')
  const [scope, setScope] = useState('')
  const [loading, setLoading] = useState(false)
  const [result, setResult] = useState<Record<string, unknown> | null>(null)

  // Diff 状态
  const [baseRef, setBaseRef] = useState('')
  const [headRef, setHeadRef] = useState('')
  const [diffResult, setDiffResult] = useState<GitDiffResult | null>(null)

  const currentModeDef = SEARCH_MODES.find((m) => m.key === mode)!

  const runSearch = async (e?: FormEvent) => {
    e?.preventDefault()
    if (mode === 'diff') {
      if (!baseRef.trim()) {
        toast.warning('请填写基准分支、标签或 Commit')
        return
      }
      setLoading(true)
      try {
        const res = await knowledgeApi.codeDiff(kbId, {
          base_ref: baseRef.trim(),
          head_ref: headRef.trim() || undefined,
          paths: scope.trim() ? [scope.trim()] : undefined,
          include_patch: true,
        })
        setDiffResult(res)
      } catch (err) {
        toast.error((err as Error).message)
      } finally {
        setLoading(false)
      }
      return
    }
    if (!query.trim() && !['widgets', 'entries', 'api_links'].includes(mode)) {
      toast.warning('请输入检索词')
      return
    }
    setLoading(true)
    try {
      const res = await knowledgeApi.codeSearch(kbId, {
        mode: mode === 'regex' ? 'grep' : mode,
        query: query.trim(),
        scope: scope.trim() || undefined,
        is_regex: mode === 'regex',
        limit: 50,
      })
      setResult(res)
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setLoading(false)
    }
  }

  if (!hasIndex) {
    return (
      <div className="flex flex-1 items-center justify-center text-xs text-muted-foreground">
        尚未同步代码，请先点击右上角「同步代码」。
      </div>
    )
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="flex flex-col gap-2.5 border-b px-5 py-3">
        <div className="flex flex-wrap items-center gap-1">
          {SEARCH_MODES.map((m) => (
            <Button
              key={m.key}
              type="button"
              size="xs"
              variant={mode === m.key ? 'default' : 'outline'}
              onClick={() => {
                setMode(m.key)
                setResult(null)
              }}
            >
              {m.key === 'diff' && <GitCompare className="size-3" />}
              {m.label}
            </Button>
          ))}
        </div>

        <form onSubmit={runSearch} className="flex flex-wrap items-center gap-2">
          {mode === 'diff' ? (
            <>
              <Input
                value={baseRef}
                onChange={(e) => setBaseRef(e.target.value)}
                placeholder="基准版本（分支/Tag/Commit，如 v1.0.0）"
                className="h-8 w-64 font-mono text-xs"
              />
              <span className="text-xs text-muted-foreground">→</span>
              <Input
                value={headRef}
                onChange={(e) => setHeadRef(e.target.value)}
                placeholder="目标版本（留空为当前分支 HEAD）"
                className="h-8 w-64 font-mono text-xs"
              />
            </>
          ) : (
            <Input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={currentModeDef.placeholder}
              className="h-8 min-w-64 flex-1 text-xs"
            />
          )}
          <Input
            value={scope}
            onChange={(e) => setScope(e.target.value)}
            placeholder="限定目录前缀（可选）"
            className="h-8 w-44 font-mono text-xs"
          />
          <Button type="submit" size="sm" className="h-8" disabled={loading}>
            {loading ? <LoaderCircle className="size-3.5 animate-spin" /> : <Search className="size-3.5" />}
            {mode === 'diff' ? '对比' : '查询'}
          </Button>
        </form>
      </div>

      <div className="min-h-0 flex-1 overflow-auto p-5">
        {mode === 'diff' ? (
          diffResult ? (
            <DiffResultView diff={diffResult} onJumpToCode={onJumpToCode} />
          ) : (
            <p className="py-10 text-center text-xs text-muted-foreground">
              输入两个分支、标签或 Commit 即可实时查看变更清单与源码差异
            </p>
          )
        ) : !result ? (
          <p className="py-10 text-center text-xs text-muted-foreground">
            选择模式并输入关键词查询，点击任意命中项直接跳转源码定位
          </p>
        ) : (
          <SearchResultList mode={mode} result={result} onJumpToCode={onJumpToCode} />
        )}
      </div>
    </div>
  )
}

function SearchResultList({
  mode,
  result,
  onJumpToCode,
}: {
  mode: CodeSearchMode
  result: Record<string, unknown>
  onJumpToCode: (path: string, lineStart?: number, lineEnd?: number) => void
}) {
  if (mode === 'bm25') {
    const hits = (result.hits as CodeBm25Hit[]) || []
    if (!hits.length) return <EmptyResult />
    return (
      <div className="space-y-2">
        {hits.map((h, i) => (
          <button
            key={`${h.path}-${i}`}
            type="button"
            onClick={() => onJumpToCode(h.path, 1)}
            className="block w-full rounded-lg border p-3 text-left transition-colors hover:border-primary/40 hover:bg-muted/30"
          >
            <div className="flex items-center justify-between gap-2">
              <span className="truncate font-mono text-xs font-medium text-primary">{h.path}</span>
              <span className="shrink-0 font-mono text-[11px] text-muted-foreground">
                {h.lang} · {h.score.toFixed(2)}
              </span>
            </div>
            {h.snippet && (
              <p className="mt-1 line-clamp-2 font-mono text-[11.5px] text-muted-foreground">{h.snippet}</p>
            )}
          </button>
        ))}
      </div>
    )
  }

  if (mode === 'grep' || mode === 'regex') {
    const matches = (result.matches as CodeGrepMatch[]) || []
    if (!matches.length) return <EmptyResult />
    return (
      <div className="space-y-1.5">
        {matches.map((m, i) => (
          <button
            key={`${m.file}-${m.line}-${i}`}
            type="button"
            onClick={() => onJumpToCode(m.file, m.line, m.line)}
            className="flex w-full items-baseline gap-3 rounded-lg border px-3 py-2 text-left font-mono text-xs transition-colors hover:border-primary/40 hover:bg-muted/30"
          >
            <span className="shrink-0 text-primary">
              {m.file}:{m.line}
            </span>
            <span className="min-w-0 flex-1 truncate text-foreground/85">{m.text}</span>
          </button>
        ))}
      </div>
    )
  }

  if (mode === 'symbol') {
    const hits = (result.hits as CodeSymbolHit[]) || []
    if (!hits.length) return <EmptyResult />
    return (
      <div className="space-y-1.5">
        {hits.map((s, i) => (
          <button
            key={`${s.file}-${s.line_start}-${i}`}
            type="button"
            onClick={() => onJumpToCode(s.file, s.line_start, s.line_end)}
            className="block w-full rounded-lg border px-3 py-2 text-left transition-colors hover:border-primary/40 hover:bg-muted/30"
          >
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Badge variant="outline" className="font-mono text-[10px]">
                  {s.kind}
                </Badge>
                <span className="font-mono text-xs font-medium">{s.qualified_name}</span>
              </div>
              <span className="font-mono text-[11px] text-primary">
                {s.file}:{s.line_start}
              </span>
            </div>
            {s.signature && (
              <p className="mt-1 truncate font-mono text-[11px] text-muted-foreground">{s.signature}</p>
            )}
          </button>
        ))}
      </div>
    )
  }

  if (mode === 'hierarchy') {
    const h = result.hierarchy as
      | {
          class?: string
          location?: { file?: string; line_start?: number }
          ancestors?: string[]
          descendants?: Array<{ name: string; depth: number; file: string; line_start: number }>
        }
      | undefined
    if (!h?.class) return <EmptyResult />
    return (
      <div className="space-y-4 text-xs">
        <div className="rounded-lg border p-3">
          <div className="flex items-center justify-between">
            <span className="font-mono text-sm font-semibold">{h.class}</span>
            {h.location?.file && (
              <Button
                size="xs"
                variant="outline"
                onClick={() => onJumpToCode(h.location!.file!, h.location!.line_start)}
              >
                {h.location.file}:{h.location.line_start}
              </Button>
            )}
          </div>
          <div className="mt-2">
            <span className="text-muted-foreground">祖先类链：</span>
            {h.ancestors?.length ? (
              <span className="font-mono">{h.ancestors.join(' → ')}</span>
            ) : (
              <span className="text-muted-foreground">无</span>
            )}
          </div>
        </div>
        {h.descendants && h.descendants.length > 0 && (
          <div className="space-y-1.5">
            <div className="font-medium text-muted-foreground">派生子类（{h.descendants.length}）</div>
            {h.descendants.map((d, i) => (
              <button
                key={`${d.name}-${i}`}
                type="button"
                onClick={() => d.file && onJumpToCode(d.file, d.line_start)}
                className="flex w-full items-center justify-between rounded-lg border px-3 py-1.5 text-left font-mono hover:border-primary/40"
              >
                <span>{d.name}</span>
                <span className="text-[11px] text-primary">
                  {d.file}:{d.line_start}
                </span>
              </button>
            ))}
          </div>
        )}
      </div>
    )
  }

  if (mode === 'callers') {
    const hits = (result.hits as CodeCallerHit[]) || []
    if (!hits.length) return <EmptyResult />
    return (
      <div className="space-y-1.5">
        {hits.map((c, i) => (
          <button
            key={`${c.file}-${c.line_start}-${i}`}
            type="button"
            onClick={() => onJumpToCode(c.file, c.line_start, c.line_end)}
            className="block w-full rounded-lg border px-3 py-2 text-left text-xs hover:border-primary/40 hover:bg-muted/30"
          >
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2 font-mono">
                <Badge variant="outline" className="text-[10px]">
                  {c.kind}
                </Badge>
                <span>{c.caller || c.receiver || '(top-level)'}</span>
                <span className="text-muted-foreground">→</span>
                <span className="font-medium">{c.handler || c.callee}</span>
              </div>
              <span className="font-mono text-[11px] text-primary">
                {c.file}:{c.line_start}
              </span>
            </div>
          </button>
        ))}
      </div>
    )
  }

  if (mode === 'api_links') {
    const inner = result.result as
      | {
          frontend_to_backend_links?: Array<{
            frontend_file: string
            frontend_line: number
            method: string
            url: string
            backend_targets: Array<{ file: string; line: number; handler: string }>
          }>
          backend_routes?: Array<{ file: string; line: number; method: string; url: string; handler: string }>
        }
      | undefined
    const links = inner?.frontend_to_backend_links || []
    const routes = inner?.backend_routes || []
    if (!links.length && !routes.length) return <EmptyResult />
    return (
      <div className="space-y-4 text-xs">
        {links.length > 0 && (
          <div className="space-y-1.5">
            <div className="font-medium text-muted-foreground">前后端调用链路（{links.length}）</div>
            {links.map((l, i) => (
              <div key={`${l.frontend_file}-${i}`} className="rounded-lg border p-2.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2 font-mono">
                    <Badge variant="secondary" className="text-[10px]">
                      {l.method}
                    </Badge>
                    <span className="font-medium">{l.url}</span>
                  </div>
                  <button
                    type="button"
                    onClick={() => onJumpToCode(l.frontend_file, l.frontend_line)}
                    className="font-mono text-[11px] text-primary hover:underline"
                  >
                    前端 {l.frontend_file}:{l.frontend_line}
                  </button>
                </div>
                {l.backend_targets.length > 0 && (
                  <div className="mt-1.5 flex flex-wrap gap-2">
                    {l.backend_targets.map((b, j) => (
                      <button
                        key={`${b.file}-${j}`}
                        type="button"
                        onClick={() => onJumpToCode(b.file, b.line)}
                        className="rounded bg-muted px-2 py-0.5 font-mono text-[11px] text-foreground hover:text-primary"
                      >
                        后端 {b.handler} ({b.file}:{b.line})
                      </button>
                    ))}
                  </div>
                )}
              </div>
            ))}
          </div>
        )}
        {routes.length > 0 && (
          <div className="space-y-1.5">
            <div className="font-medium text-muted-foreground">后端路由清单（{routes.length}）</div>
            {routes.map((r, i) => (
              <button
                key={`${r.file}-${r.line}-${i}`}
                type="button"
                onClick={() => onJumpToCode(r.file, r.line)}
                className="flex w-full items-center justify-between gap-2 rounded-lg border px-3 py-1.5 text-left font-mono hover:border-primary/40"
              >
                <div className="flex items-center gap-2">
                  <Badge variant="outline" className="text-[10px]">
                    {r.method}
                  </Badge>
                  <span>{r.url}</span>
                  {r.handler && <span className="text-muted-foreground">({r.handler})</span>}
                </div>
                <span className="text-[11px] text-primary">
                  {r.file}:{r.line}
                </span>
              </button>
            ))}
          </div>
        )}
      </div>
    )
  }

  if (mode === 'widgets') {
    const hits = (result.hits as CodeWidgetHit[]) || []
    if (!hits.length) return <EmptyResult />
    return (
      <div className="space-y-1.5">
        {hits.map((w, i) => (
          <button
            key={`${w.file}-${w.line_start}-${i}`}
            type="button"
            onClick={() => onJumpToCode(w.file, w.line_start, w.line_end)}
            className="block w-full rounded-lg border px-3 py-2 text-left text-xs hover:border-primary/40 hover:bg-muted/30"
          >
            <div className="flex items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-1.5">
                <Badge variant="outline" className="font-mono text-[10px]">
                  {w.widget_type}
                </Badge>
                <span className="font-medium">{w.label_zh || w.label_raw || w.var_name}</span>
                {w.var_name && <span className="font-mono text-[11px] text-muted-foreground">({w.var_name})</span>}
              </div>
              <span className="font-mono text-[11px] text-primary">
                {w.file}:{w.line_start}
              </span>
            </div>
            {w.properties && Object.keys(w.properties).length > 0 && (
              <p className="mt-1 truncate font-mono text-[11px] text-muted-foreground">
                {JSON.stringify(w.properties)}
              </p>
            )}
          </button>
        ))}
      </div>
    )
  }

  if (mode === 'entries') {
    const hits = (result.hits as CodeEntryHit[]) || []
    if (!hits.length) return <EmptyResult />
    return (
      <div className="space-y-1.5">
        {hits.map((en, i) => (
          <button
            key={`${en.file}-${en.line_start}-${i}`}
            type="button"
            onClick={() => onJumpToCode(en.file, en.line_start, en.line_end)}
            className="block w-full rounded-lg border px-3 py-2 text-left text-xs hover:border-primary/40 hover:bg-muted/30"
          >
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Badge variant="outline" className="text-[10px]">
                  {en.category}
                </Badge>
                <span className="font-medium">{en.display_text || en.target_hint}</span>
              </div>
              <span className="font-mono text-[11px] text-primary">
                {en.file}:{en.line_start}
              </span>
            </div>
            {en.target_file && (
              <p className="mt-1 font-mono text-[11px] text-muted-foreground">目标：{en.target_file}</p>
            )}
          </button>
        ))}
      </div>
    )
  }

  if (mode === 'i18n') {
    const hits = (result.hits as CodeTranslationHit[]) || []
    if (!hits.length) return <EmptyResult />
    return (
      <div className="space-y-1.5">
        {hits.map((t, i) => (
          <button
            key={`${t.file}-${t.line}-${i}`}
            type="button"
            onClick={() => onJumpToCode(t.file, t.line)}
            className="flex w-full items-center justify-between gap-3 rounded-lg border px-3 py-2 text-left text-xs hover:border-primary/40 hover:bg-muted/30"
          >
            <div className="min-w-0 flex-1">
              <span className="font-medium">{t.translated}</span>
              <span className="mx-2 text-muted-foreground">↔</span>
              <span className="font-mono text-muted-foreground">{t.source_text}</span>
              {t.context && (
                <Badge variant="secondary" className="ml-2 font-mono text-[10px]">
                  {t.context}
                </Badge>
              )}
            </div>
            <span className="shrink-0 font-mono text-[11px] text-primary">
              {t.file}:{t.line}
            </span>
          </button>
        ))}
      </div>
    )
  }

  return <EmptyResult />
}

function EmptyResult() {
  return <p className="py-10 text-center text-xs text-muted-foreground">未找到匹配结果</p>
}

function DiffResultView({
  diff,
  onJumpToCode,
}: {
  diff: GitDiffResult
  onJumpToCode: (path: string, lineStart?: number) => void
}) {
  const patchLines = useMemo(() => (diff.patch ? diff.patch.replace(/\r\n/g, '\n').split('\n') : []), [diff.patch])
  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center gap-3 text-xs">
        <Badge variant="outline" className="font-mono">
          {diff.base_ref} ({diff.base_commit.slice(0, 8)}) → {diff.head_ref} ({diff.head_commit.slice(0, 8)})
        </Badge>
        <span className="font-mono text-muted-foreground">{diff.total_files} 个文件变更</span>
        <span className="font-mono text-emerald-600 dark:text-emerald-400">+{diff.total_additions}</span>
        <span className="font-mono text-rose-600 dark:text-rose-400">-{diff.total_deletions}</span>
      </div>

      <div className="space-y-1">
        {diff.files.map((f, i) => (
          <button
            key={`${f.path}-${i}`}
            type="button"
            onClick={() => f.status !== 'D' && onJumpToCode(f.path, 1)}
            className="flex w-full items-center justify-between gap-2 rounded-md border px-3 py-1.5 text-left font-mono text-xs hover:border-primary/40"
          >
            <div className="flex items-center gap-2">
              <Badge variant="secondary" className="w-6 justify-center text-[10px]">
                {f.status}
              </Badge>
              <span>{f.old_path ? `${f.old_path} → ${f.path}` : f.path}</span>
            </div>
            <span className="text-[11px] text-muted-foreground">
              +{f.additions} / -{f.deletions}
            </span>
          </button>
        ))}
      </div>

      {patchLines.length > 0 && (
        <div className="overflow-auto rounded-lg border bg-background">
          <pre className="p-3 font-mono text-[12px] leading-relaxed">
            {patchLines.map((line, i) => (
              <div
                key={i}
                className={cn(
                  'px-1.5',
                  line.startsWith('+++') || line.startsWith('---')
                    ? 'bg-muted/60 font-semibold'
                    : line.startsWith('@@')
                      ? 'bg-sky-500/10 text-sky-700 dark:text-sky-300'
                      : line.startsWith('+')
                        ? 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
                        : line.startsWith('-')
                          ? 'bg-rose-500/10 text-rose-700 dark:text-rose-300'
                          : '',
                )}
              >
                {line || ' '}
              </div>
            ))}
          </pre>
        </div>
      )}
    </div>
  )
}

// ============================================================================
// Tab 4: 设置与成员
// ============================================================================

function CodeSettingsAndMembersTab({
  kbId,
  base,
  repo,
  spaces,
  canEdit,
  onUpdated,
}: {
  kbId: string
  base: KbBaseView
  repo: KbBaseView['code_repo']
  spaces: KbSpaceView[]
  canEdit: boolean
  onUpdated: () => void
}) {
  const qc = useQueryClient()
  const [name, setName] = useState(base.name)
  const [desc, setDesc] = useState(base.description)
  const [repoUrl, setRepoUrl] = useState(repo?.repo_url || '')
  const [branch, setBranch] = useState(repo?.branch || 'main')
  const [credId, setCredId] = useState(repo?.git_credential_id || NONE_VAL)
  const [linkedProjId, setLinkedProjId] = useState(repo?.linked_project_id || NONE_VAL)
  const [subpath, setSubpath] = useState(repo?.subpath || '')
  const [excludesText, setExcludesText] = useState((repo?.exclude_globs || []).join('\n'))
  const [moveSpaceTarget, setMoveSpaceTarget] = useState(base.space_id)
  const [saving, setSaving] = useState(false)
  const [branches, setBranches] = useState<string[]>([])
  const [fetchingBranches, setFetchingBranches] = useState(false)

  useEffect(() => {
    setName(base.name)
    setDesc(base.description)
    setRepoUrl(repo?.repo_url || '')
    setBranch(repo?.branch || 'main')
    setCredId(repo?.git_credential_id || NONE_VAL)
    setLinkedProjId(repo?.linked_project_id || NONE_VAL)
    setSubpath(repo?.subpath || '')
    setExcludesText((repo?.exclude_globs || []).join('\n'))
    setMoveSpaceTarget(base.space_id)
  }, [base, repo])

  const projectsQ = useQuery({
    queryKey: ['kb-code-projects'],
    queryFn: knowledgeApi.codeListProjects,
    enabled: canEdit,
    staleTime: 60_000,
  })
  const credsQ = useQuery({
    queryKey: ['kb-code-creds'],
    queryFn: knowledgeApi.codeListGitCredentials,
    enabled: canEdit,
    staleTime: 60_000,
  })
  const membersQ = useQuery({
    queryKey: ['kb-base-members', kbId],
    queryFn: () => knowledgeApi.listBaseMembers(kbId),
  })

  const projects = projectsQ.data || []
  const creds = credsQ.data || []

  const handleFetchBranches = async () => {
    if (!repoUrl.trim()) {
      toast.warning('请先填写 Git 仓库地址')
      return
    }
    setFetchingBranches(true)
    try {
      const res = await knowledgeApi.codeQueryBranches({
        repo_url: repoUrl.trim(),
        git_credential_id: credId === NONE_VAL ? '' : credId,
        project_id: linkedProjId === NONE_VAL ? '' : linkedProjId,
      })
      const list = res.branches || []
      setBranches(list)
      if (list.length > 0 && !list.includes(branch)) {
        setBranch(res.default_branch && list.includes(res.default_branch) ? res.default_branch : list[0])
      }
      toast.success(`已获取 ${list.length} 个远端分支`)
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setFetchingBranches(false)
    }
  }

  const handleSave = async (e: FormEvent) => {
    e.preventDefault()
    setSaving(true)
    try {
      const proj = projects.find((p) => p.id === linkedProjId)
      const exclude_globs = excludesText
        .split(/[\n,]/)
        .map((s) => s.trim())
        .filter(Boolean)
      await knowledgeApi.updateBase(kbId, {
        name: name.trim(),
        description: desc.trim(),
        code_repo: {
          repo_url: repoUrl.trim(),
          branch: branch.trim() || 'main',
          git_credential_id: credId === NONE_VAL ? '' : credId,
          linked_project_id: linkedProjId === NONE_VAL ? '' : linkedProjId,
          linked_project_name: proj?.name || (linkedProjId === NONE_VAL ? '' : repo?.linked_project_name || ''),
          subpath: subpath.trim(),
          exclude_globs,
        },
      })
      if (moveSpaceTarget && moveSpaceTarget !== base.space_id) {
        await knowledgeApi.moveBase(kbId, moveSpaceTarget)
      }
      toast.success('代码知识库设置已保存')
      void qc.invalidateQueries({ queryKey: ['kb-code-overview', kbId] })
      void qc.invalidateQueries({ queryKey: ['kb-base-detail', kbId] })
      onUpdated()
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setSaving(false)
    }
  }

  return (
    <div className="flex max-w-3xl flex-col gap-8">
      <form onSubmit={handleSave} className="flex flex-col gap-4">
        <FieldGroup className="grid grid-cols-1 gap-4 sm:grid-cols-2">
          <Field>
            <FieldLabel>知识库名称</FieldLabel>
            <Input disabled={!canEdit} value={name} onChange={(e) => setName(e.target.value)} />
          </Field>
          <Field>
            <FieldLabel>所属空间</FieldLabel>
            <Select disabled={!canEdit} value={moveSpaceTarget} onValueChange={setMoveSpaceTarget}>
              <SelectTrigger className="w-full">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {spaces.map((sp) => (
                  <SelectItem key={sp.id} value={sp.id}>
                    {sp.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </Field>
        </FieldGroup>

        <Field>
          <FieldLabel>描述</FieldLabel>
          <Textarea disabled={!canEdit} rows={2} value={desc} onChange={(e) => setDesc(e.target.value)} />
        </Field>

        <div className="rounded-xl border p-4">
          <div className="mb-3 flex items-center gap-1.5 text-sm font-semibold">
            <GitBranch className="size-4 text-primary" /> 仓库与索引范围
          </div>
          <div className="flex flex-col gap-4">
            <Field>
              <FieldLabel>Git 仓库地址</FieldLabel>
              <Input
                disabled={!canEdit}
                value={repoUrl}
                onChange={(e) => setRepoUrl(e.target.value)}
                className="font-mono text-xs"
              />
            </Field>
            <FieldGroup className="grid grid-cols-1 gap-4 sm:grid-cols-2">
              <Field>
                <FieldLabel>Git 凭据</FieldLabel>
                <Select disabled={!canEdit} value={credId} onValueChange={setCredId}>
                  <SelectTrigger className="w-full">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value={NONE_VAL}>自动匹配 / 公开仓库</SelectItem>
                    {creds.map((c) => (
                      <SelectItem key={c.id} value={c.id}>
                        {c.name}
                        {c.host_pattern || c.auth_type ? ` (${c.host_pattern || c.auth_type})` : ''}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </Field>
              <Field>
                <FieldLabel>跟踪分支</FieldLabel>
                <div className="flex gap-1.5">
                  {branches.length > 0 ? (
                    <Select disabled={!canEdit} value={branch} onValueChange={setBranch}>
                      <SelectTrigger className="flex-1 font-mono text-xs">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {branches.map((b) => (
                          <SelectItem key={b} value={b}>
                            {b}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  ) : (
                    <Input
                      disabled={!canEdit}
                      value={branch}
                      onChange={(e) => setBranch(e.target.value)}
                      className="flex-1 font-mono text-xs"
                    />
                  )}
                  {canEdit && (
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      onClick={handleFetchBranches}
                      disabled={fetchingBranches}
                    >
                      {fetchingBranches ? <LoaderCircle className="size-3.5 animate-spin" /> : '获取分支'}
                    </Button>
                  )}
                </div>
              </Field>
              <Field>
                <FieldLabel className="flex items-center gap-1">
                  关联测试项目
                  <HelpTip content="关联后，排查该项目的失败测试任务时 AI 可自动借助本代码库快速查码。" />
                </FieldLabel>
                <Select disabled={!canEdit} value={linkedProjId} onValueChange={setLinkedProjId}>
                  <SelectTrigger className="w-full">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value={NONE_VAL}>不关联</SelectItem>
                    {projects.map((p) => (
                      <SelectItem key={p.id} value={p.id}>
                        {p.name}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </Field>
              <Field>
                <FieldLabel className="flex items-center gap-1">
                  子目录限定（可选）
                  <HelpTip content="超大 Monorepo 可仅索引指定子目录，如 packages/core。" />
                </FieldLabel>
                <Input
                  disabled={!canEdit}
                  value={subpath}
                  onChange={(e) => setSubpath(e.target.value)}
                  placeholder="留空索引整个仓库"
                  className="font-mono text-xs"
                />
              </Field>
            </FieldGroup>

            <Field>
              <FieldLabel>排除路径 Glob（每行一条，可选）</FieldLabel>
              <Textarea
                disabled={!canEdit}
                rows={3}
                value={excludesText}
                onChange={(e) => setExcludesText(e.target.value)}
                placeholder={'third_party/**\ngenerated/**\n*.min.js'}
                className="font-mono text-xs"
              />
            </Field>
          </div>
        </div>

        {canEdit && (
          <div className="flex justify-end">
            <Button type="submit" disabled={saving}>
              {saving ? <LoaderCircle className="size-3.5 animate-spin" /> : <Save className="size-3.5" />}
              保存配置
            </Button>
          </div>
        )}
      </form>

      <div className="border-t pt-6">
        <div className="mb-3 flex items-center gap-1.5 text-sm font-semibold">
          <Users className="size-4 text-primary" /> 成员权限
        </div>
        <MemberEditor
          members={membersQ.data || []}
          loading={membersQ.isPending}
          canEdit={canEdit}
          hint="空间成员角色自动向下继承，库级成员可为特定人员授予只读或管理员权限。"
          onSave={async (next) => {
            await knowledgeApi.updateBaseMembers(kbId, next)
            void qc.invalidateQueries({ queryKey: ['kb-base-members', kbId] })
            onUpdated()
          }}
        />
      </div>
    </div>
  )
}
