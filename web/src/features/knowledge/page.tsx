import { useCallback, useEffect, useMemo, useRef, useState, type DragEvent, type FormEvent } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import {
  ArrowLeft,
  ArrowRightLeft,
  BookOpen,
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  Clock,
  Database,
  Eye,
  FileText,
  FolderOpen,
  FolderPlus,
  FolderTree,
  List,
  LoaderCircle,
  PanelLeft,
  Plus,
  RefreshCw,
  RotateCcw,
  Save,
  Search,
  Settings2,
  Sparkles,
  Square,
  Trash2,
  Upload,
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
import { Card, CardContent } from '@/components/ui/card'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Field, FieldDescription, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { useSidebar } from '@/components/ui/sidebar'
import { Switch } from '@/components/ui/switch'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Textarea } from '@/components/ui/textarea'
import { aiApi } from '@/features/ai/api'
import { cn } from '@/lib/utils'
import { formatFileSize, knowledgeApi } from './api'
import { CHUNK_STRATEGIES, ChunkStrategyFields, DEFAULT_SEPARATORS } from './chunk-strategy-fields'
import { KnowledgeExplorerTree, type ExplorerSelection } from './explorer-tree'
import { FileIcon, FolderIcon } from './file-icon'
import { MemberEditor } from './member-editor'
import {
  buildScopeFileTree,
  collectAllFolderKeys,
  collectFolderDocIds,
  filterScopeFileTree,
  flattenScopeFiles,
} from './scope-tree'
import type {
  KbBaseConfig,
  KbBaseView,
  KbDocumentRecord,
  KbSearchResponse,
  KbSpaceRetrievalConfig,
  KbSpaceView,
} from './types'
import { DocumentSidePane, DocumentViewerDialog, type DocumentViewerTarget } from './viewer-dialog'

const NONE_VAL = '__none__'

type SelectedTarget = ExplorerSelection

interface DroppedFileItem {
  file: File
  relativePath: string
}

async function readEntryFiles(entry: FileSystemEntry, prefix = ''): Promise<DroppedFileItem[]> {
  if (entry.isFile) {
    const file = await new Promise<File>((resolve, reject) =>
      (entry as FileSystemFileEntry).file(resolve, reject),
    )
    return [{ file, relativePath: prefix ? `${prefix}/${file.name}` : file.name }]
  }
  if (entry.isDirectory) {
    const reader = (entry as FileSystemDirectoryEntry).createReader()
    const dirPath = prefix ? `${prefix}/${entry.name}` : entry.name
    const out: DroppedFileItem[] = []
    while (true) {
      const batch = await new Promise<FileSystemEntry[]>((resolve, reject) =>
        reader.readEntries(resolve, reject),
      )
      if (!batch.length) break
      for (const child of batch) {
        out.push(...(await readEntryFiles(child, dirPath)))
      }
    }
    return out
  }
  return []
}

async function extractDroppedItems(dt: DataTransfer): Promise<DroppedFileItem[]> {
  const items = Array.from(dt.items || [])
  const entries = items
    .map((it) => (it as DataTransferItem & { webkitGetAsEntry?: () => FileSystemEntry | null }).webkitGetAsEntry?.())
    .filter((e): e is FileSystemEntry => Boolean(e))
  if (entries.length > 0) {
    const all: DroppedFileItem[] = []
    for (const entry of entries) {
      all.push(...(await readEntryFiles(entry)))
    }
    return all
  }
  return Array.from(dt.files || []).map((file) => ({
    file,
    relativePath: (file as File & { webkitRelativePath?: string }).webkitRelativePath || file.name,
  }))
}

function ancestorFolderKeys(kbId: string, relativePath?: string): string[] {
  const parts = (relativePath || '').replaceAll('\\', '/').split('/').filter(Boolean).slice(0, -1)
  const keys: string[] = []
  for (let i = 0; i < parts.length; i += 1) {
    keys.push(`folder:${kbId}:${parts.slice(0, i + 1).join('/')}`)
  }
  return keys
}

function statusBadge(doc: KbDocumentRecord) {
  switch (doc.parse_status) {
    case 'completed':
      return (
        <Badge variant="secondary" className="gap-1 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300">
          <CheckCircle2 className="size-3" /> 已完成
        </Badge>
      )
    case 'failed':
      return (
        <Badge variant="destructive" className="gap-1" title={doc.error_message}>
          <XCircle className="size-3" /> 解析失败
        </Badge>
      )
    case 'cancelled':
      return (
        <Badge variant="outline" className="gap-1 text-muted-foreground">
          <Square className="size-2.5" /> 已停止
        </Badge>
      )
    case 'processing':
    case 'finalizing':
      return (
        <Badge variant="secondary" className="gap-1 bg-blue-500/12 text-blue-700 dark:text-blue-300">
          <LoaderCircle className="size-3 animate-spin" /> {doc.parse_stage || '解析中'}
        </Badge>
      )
    default:
      return (
        <Badge variant="outline" className="gap-1 text-muted-foreground">
          <Clock className="size-3" /> 排队中
        </Badge>
      )
  }
}

export default function KnowledgePage() {
  const qc = useQueryClient()
  const { open: railOpen, setOpen: setRailOpen, openMobile, setOpenMobile, toggleSidebar } = useSidebar()
  const [selected, setSelected] = useState<SelectedTarget | null>(null)
  const [expandedKeys, setExpandedKeys] = useState<Set<string>>(() => new Set())
  const [treeFilter, setTreeFilter] = useState('')
  const [viewerTarget, setViewerTarget] = useState<DocumentViewerTarget | null>(null)
  const [inlineDocTarget, setInlineDocTarget] = useState<DocumentViewerTarget | null>(null)

  const expandKeys = useCallback((...keys: string[]) => {
    setExpandedKeys((prev) => {
      if (keys.every((k) => prev.has(k))) return prev
      const next = new Set(prev)
      for (const k of keys) next.add(k)
      return next
    })
  }, [])

  const toggleTreeKey = useCallback((key: string) => {
    setExpandedKeys((prev) => {
      const next = new Set(prev)
      if (!next.delete(key)) next.add(key)
      return next
    })
  }, [])

  // 创建弹窗状态
  const [createSpaceOpen, setCreateSpaceOpen] = useState(false)
  const [newSpaceName, setNewSpaceName] = useState('')
  const [newSpaceDesc, setNewSpaceDesc] = useState('')
  const [creatingSpace, setCreatingSpace] = useState(false)

  const [createBaseSpaceId, setCreateBaseSpaceId] = useState<string | null>(null)
  const [newBaseName, setNewBaseName] = useState('')
  const [newBaseDesc, setNewBaseDesc] = useState('')
  const [newBaseEmbModel, setNewBaseEmbModel] = useState<string>('__default__')
  const [newBaseStrategy, setNewBaseStrategy] = useState<string>('__default__')
  const [creatingBase, setCreatingBase] = useState(false)

  const treeQ = useQuery({
    queryKey: ['kb-tree'],
    queryFn: knowledgeApi.getTree,
  })
  const spacesQ = useQuery({
    queryKey: ['kb-spaces'],
    queryFn: knowledgeApi.listSpaces,
  })
  const modelsQ = useQuery({
    queryKey: ['kb-models-list'],
    queryFn: async () => {
      try {
        return await aiApi.listModels()
      } catch {
        return []
      }
    },
    staleTime: 60_000,
  })

  const tree = treeQ.data || []
  const spaces = spacesQ.data || []
  const models = modelsQ.data || []

  // 默认自动选中并展开第一个空间及第一个知识库（左侧即刻展示文件夹与文件目录树）
  useEffect(() => {
    if (selected || tree.length === 0) return
    const firstSpace = tree[0]
    if (firstSpace.bases.length > 0) {
      const firstBase = firstSpace.bases[0]
      expandKeys(`space:${firstSpace.id}`, `kb:${firstBase.id}`)
      setSelected({ kind: 'kb', id: firstBase.id, spaceId: firstSpace.id })
    } else {
      expandKeys(`space:${firstSpace.id}`)
      setSelected({ kind: 'space', id: firstSpace.id })
    }
  }, [tree, selected, expandKeys])

  const openInlineDoc = useCallback(
    (
      target: DocumentViewerTarget,
      kbId: string,
      spaceId: string,
      relativePath?: string,
    ) => {
      expandKeys(`space:${spaceId}`, `kb:${kbId}`, ...ancestorFolderKeys(kbId, relativePath))
      setSelected({ kind: 'doc', id: target.docId, kbId, spaceId })
      setInlineDocTarget((prev) => ({
        ...target,
        initialTab: target.initialTab ?? 'preview',
        navigationSeq: (prev?.navigationSeq ?? 0) + 1,
      }))
    },
    [expandKeys],
  )

  const refreshTree = () => {
    void qc.invalidateQueries({ queryKey: ['kb-tree'] })
    void qc.invalidateQueries({ queryKey: ['kb-spaces'] })
    void qc.invalidateQueries({ queryKey: ['kb-tree-picker'] })
  }

  const handleCreateSpace = async (e: FormEvent) => {
    e.preventDefault()
    if (!newSpaceName.trim()) return
    setCreatingSpace(true)
    try {
      const created = await knowledgeApi.createSpace({
        name: newSpaceName.trim(),
        description: newSpaceDesc.trim(),
      })
      toast.success(`知识空间「${created.name}」已创建`)
      setCreateSpaceOpen(false)
      setNewSpaceName('')
      setNewSpaceDesc('')
      expandKeys(`space:${created.id}`)
      setSelected({ kind: 'space', id: created.id })
      refreshTree()
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setCreatingSpace(false)
    }
  }

  const handleCreateBase = async (e: FormEvent) => {
    e.preventDefault()
    if (!createBaseSpaceId || !newBaseName.trim()) return
    setCreatingBase(true)
    try {
      const created = await knowledgeApi.createBase({
        space_id: createBaseSpaceId,
        name: newBaseName.trim(),
        description: newBaseDesc.trim(),
        ...(newBaseEmbModel === '__default__'
          ? {}
          : { embedding_model_id: newBaseEmbModel === NONE_VAL ? '' : newBaseEmbModel }),
        ...(newBaseStrategy === '__default__'
          ? {}
          : { config: { chunk_strategy: newBaseStrategy } }),
      })
      toast.success(`知识库「${created.name}」已创建`)
      expandKeys(`space:${createBaseSpaceId}`, `kb:${created.id}`)
      setSelected({ kind: 'kb', id: created.id, spaceId: createBaseSpaceId })
      setCreateBaseSpaceId(null)
      setNewBaseName('')
      setNewBaseDesc('')
      setNewBaseEmbModel('__default__')
      setNewBaseStrategy('__default__')
      refreshTree()
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setCreatingBase(false)
    }
  }

  const selectedSpace =
    selected?.kind === 'space' ? spaces.find((s) => s.id === selected.id) || null : null

  const explorerContent = (isSheet: boolean) => (
    <div className="flex h-full flex-col overflow-hidden">
      <div className="flex h-12 shrink-0 items-center justify-between gap-2 border-b border-sidebar-border px-3.5">
        <div className="flex min-w-0 items-center gap-1.5 text-sm font-semibold">
          <BookOpen className="size-4 shrink-0 text-primary" />
          <span className="truncate">知识库</span>
        </div>
        <div className="flex shrink-0 items-center gap-1">
          <Button
            size="xs"
            variant="outline"
            onClick={() => setCreateSpaceOpen(true)}
            data-testid="kb-create-space-btn"
          >
            <Plus className="size-3.5" /> 新建空间
          </Button>
          {!isSheet && (
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="size-7 text-muted-foreground hover:text-foreground"
              onClick={() => setRailOpen(false)}
              aria-label="收起知识目录"
              title="收起知识目录"
            >
              <ChevronLeft className="size-4" />
            </Button>
          )}
        </div>
      </div>

      <div className="flex flex-col gap-2 border-b border-sidebar-border p-2.5">
        <div className="relative">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            value={treeFilter}
            onChange={(e) => setTreeFilter(e.target.value)}
            placeholder="筛选空间、知识库或文件…"
            className="h-8 bg-background pl-8 text-xs"
          />
        </div>
        <Button
          type="button"
          variant={selected?.kind === 'search' ? 'default' : 'secondary'}
          size="sm"
          className="h-8 w-full justify-start gap-2 text-xs"
          onClick={() => {
            setSelected({ kind: 'search' })
            if (isSheet) setOpenMobile(false)
          }}
          data-testid="kb-search-debug-nav"
        >
          <Sparkles className="size-3.5" />
          <span>混合检索调试台</span>
        </Button>
      </div>

      {treeQ.isPending ? (
        <div className="flex flex-1 items-center justify-center gap-1.5 text-xs text-muted-foreground">
          <LoaderCircle className="size-3.5 animate-spin" /> 加载目录…
        </div>
      ) : tree.length === 0 ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center text-xs text-muted-foreground">
          <FolderTree className="size-7 opacity-40" />
          <p>暂无知识空间</p>
          <Button size="xs" onClick={() => setCreateSpaceOpen(true)}>
            <Plus className="size-3.5" /> 创建第一个空间
          </Button>
        </div>
      ) : (
        <KnowledgeExplorerTree
          tree={tree}
          filter={treeFilter}
          expanded={expandedKeys}
          selected={selected}
          onToggleKey={toggleTreeKey}
          onSelectSpace={(spaceId) => {
            expandKeys(`space:${spaceId}`)
            setSelected({ kind: 'space', id: spaceId })
            if (isSheet) setOpenMobile(false)
          }}
          onSelectBase={(kbId, spaceId) => {
            expandKeys(`space:${spaceId}`, `kb:${kbId}`)
            setSelected({ kind: 'kb', id: kbId, spaceId })
            if (isSheet) setOpenMobile(false)
          }}
          onSelectDoc={(doc, kbId, spaceId) => {
            openInlineDoc(
              { docId: doc.id, title: doc.file_name, initialTab: 'preview' },
              kbId,
              spaceId,
              doc.relative_path,
            )
            if (isSheet) setOpenMobile(false)
          }}
          onCreateBase={(spaceId) => setCreateBaseSpaceId(spaceId)}
        />
      )}
    </div>
  )

  return (
    <div className="flex h-full min-h-0 overflow-hidden" data-testid="knowledge-workspace">
      {/* 左侧知识库二级目录栏：直接紧贴最左大分类窄栏 */}
      <aside
        data-testid="kb-explorer-rail"
        data-collapsed={!railOpen}
        aria-label="知识库目录导航"
        style={railOpen ? { width: '17rem' } : undefined}
        className="tx-secondary-panel hidden h-full shrink-0 flex-col overflow-hidden md:flex"
      >
        {explorerContent(false)}
      </aside>

      <Sheet open={openMobile} onOpenChange={setOpenMobile}>
        <SheetContent side="left" className="w-72 bg-[var(--secondary-bg)] p-0">
          <SheetHeader className="sr-only">
            <SheetTitle>知识库目录导航</SheetTitle>
            <SheetDescription>知识空间与文档树导航</SheetDescription>
          </SheetHeader>
          {explorerContent(true)}
        </SheetContent>
      </Sheet>

      {/* 右侧主内容区 */}
      <main className="flex min-w-0 flex-1 flex-col overflow-hidden bg-background">
        <div
          className={cn(
            'h-10 shrink-0 items-center gap-2 border-b px-3',
            railOpen ? 'flex md:hidden' : 'flex',
          )}
        >
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="h-7 gap-1.5 px-2 text-xs text-muted-foreground hover:text-foreground"
            onClick={toggleSidebar}
            data-testid="kb-expand-explorer-btn"
          >
            <PanelLeft className="size-3.5" />
            <span>展开知识目录</span>
          </Button>
        </div>
        {!selected ? (
          <div className="flex flex-1 items-center justify-center p-8">
            <Empty>
              <EmptyHeader>
                <EmptyMedia variant="icon">
                  <BookOpen />
                </EmptyMedia>
                <EmptyTitle>开始构建团队知识库</EmptyTitle>
                <EmptyDescription>
                  内置 Rust 原生 anydoc 多格式解析 + pgvector 向量 + Tantivy 中文 BM25 混合检索。先创建一个知识空间开始吧。
                </EmptyDescription>
              </EmptyHeader>
              <EmptyContent>
                <Button onClick={() => setCreateSpaceOpen(true)}>
                  <Plus className="size-4" /> 创建知识空间
                </Button>
              </EmptyContent>
            </Empty>
          </div>
        ) : selected.kind === 'search' ? (
          <SearchDebugPane tree={tree} onOpenViewer={setViewerTarget} />
        ) : selected.kind === 'space' && selectedSpace ? (
          <SpaceDetailPane
            space={selectedSpace}
            models={models}
            onCreateBase={() => setCreateBaseSpaceId(selectedSpace.id)}
            onDeleted={() => {
              const delId = selectedSpace.id
              qc.setQueryData(['kb-tree'], (old: typeof tree | undefined) =>
                (old || []).filter((s) => s.id !== delId),
              )
              qc.setQueryData(['kb-spaces'], (old: typeof spaces | undefined) =>
                (old || []).filter((s) => s.id !== delId),
              )
              setSelected(null)
              refreshTree()
            }}
            onUpdated={refreshTree}
          />
        ) : selected.kind === 'doc' && inlineDocTarget ? (
          <DocumentSidePane
            target={inlineDocTarget}
            hideBorder
            hideClose
            onClose={() =>
              setSelected({ kind: 'kb', id: selected.kbId, spaceId: selected.spaceId })
            }
            onActiveDocChange={(nextDocId) => {
              const cachedDocs = qc.getQueryData<KbDocumentRecord[]>(['kb-base-docs', selected.kbId]) || []
              const matched = cachedDocs.find((d) => d.id === nextDocId)
              expandKeys(
                `space:${selected.spaceId}`,
                `kb:${selected.kbId}`,
                ...ancestorFolderKeys(selected.kbId, matched?.relative_path),
              )
              setSelected({ kind: 'doc', id: nextDocId, kbId: selected.kbId, spaceId: selected.spaceId })
            }}
            headerExtra={
              <Button
                type="button"
                size="xs"
                variant="outline"
                data-testid="kb-doc-back-to-base"
                onClick={() =>
                  setSelected({ kind: 'kb', id: selected.kbId, spaceId: selected.spaceId })
                }
              >
                <ArrowLeft className="size-3.5" /> 返回文档列表
              </Button>
            }
          />
        ) : selected.kind === 'kb' ? (
          <BaseDetailPane
            kbId={selected.id}
            spaceId={selected.spaceId}
            spaces={spaces}
            tree={tree}
            models={models}
            onOpenDoc={(doc) =>
              openInlineDoc(
                { docId: doc.id, title: doc.file_name, initialTab: 'preview' },
                selected.id,
                selected.spaceId,
                doc.relative_path,
              )
            }
            onFoldersUploaded={(folderPaths) => {
              expandKeys(
                `space:${selected.spaceId}`,
                `kb:${selected.id}`,
                ...folderPaths.map((p) => `folder:${selected.id}:${p}`),
              )
            }}
            onDeleted={() => {
              const delKbId = selected.id
              qc.setQueryData(['kb-tree'], (old: typeof tree | undefined) =>
                (old || []).map((s) => ({ ...s, bases: s.bases.filter((b) => b.id !== delKbId) })),
              )
              qc.removeQueries({ queryKey: ['kb-base-detail', delKbId] })
              qc.removeQueries({ queryKey: ['kb-base-docs', delKbId] })
              setSelected({ kind: 'space', id: selected.spaceId })
              refreshTree()
            }}
            onUpdated={refreshTree}
          />
        ) : (
          <div className="flex flex-1 items-center justify-center text-sm text-muted-foreground">
            正在加载…
          </div>
        )}
      </main>

      {/* 新建知识空间弹窗 */}
      <Dialog open={createSpaceOpen} onOpenChange={setCreateSpaceOpen}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>新建知识空间</DialogTitle>
            <DialogDescription>知识空间用于按产品线/团队组织知识库并统一下发成员权限。</DialogDescription>
          </DialogHeader>
          <form onSubmit={handleCreateSpace} className="flex flex-col gap-4">
            <Field>
              <FieldLabel>空间名称</FieldLabel>
              <Input
                autoFocus
                required
                value={newSpaceName}
                onChange={(e) => setNewSpaceName(e.target.value)}
                placeholder="例如：测试平台研发文档"
              />
            </Field>
            <Field>
              <FieldLabel>描述（可选）</FieldLabel>
              <Textarea
                rows={3}
                value={newSpaceDesc}
                onChange={(e) => setNewSpaceDesc(e.target.value)}
                placeholder="简要说明空间涵盖的知识范围…"
              />
            </Field>
            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setCreateSpaceOpen(false)}>
                取消
              </Button>
              <Button type="submit" disabled={creatingSpace || !newSpaceName.trim()}>
                {creatingSpace && <LoaderCircle className="size-3.5 animate-spin" />}
                创建空间
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>

      {/* 新建知识库弹窗 */}
      <Dialog open={Boolean(createBaseSpaceId)} onOpenChange={(o) => !o && setCreateBaseSpaceId(null)}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>新建知识库</DialogTitle>
            <DialogDescription>可绑定嵌入模型开启混合检索，或留空以纯中文 BM25 模式快速启用。</DialogDescription>
          </DialogHeader>
          <form onSubmit={handleCreateBase} className="flex flex-col gap-4">
            <Field>
              <FieldLabel>知识库名称</FieldLabel>
              <Input
                autoFocus
                required
                value={newBaseName}
                onChange={(e) => setNewBaseName(e.target.value)}
                placeholder="例如：排障手册与 FAQ"
              />
            </Field>
            <Field>
              <FieldLabel>描述（可选）</FieldLabel>
              <Textarea
                rows={2}
                value={newBaseDesc}
                onChange={(e) => setNewBaseDesc(e.target.value)}
                placeholder="说明该知识库包含的文档类型与使用场景…"
              />
            </Field>
            <Field>
              <FieldLabel>嵌入模型（Embedding）</FieldLabel>
              <Select value={newBaseEmbModel} onValueChange={setNewBaseEmbModel}>
                <SelectTrigger className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__default__">继承平台默认嵌入模型</SelectItem>
                  <SelectItem value={NONE_VAL}>不绑定（纯 BM25 关键词检索）</SelectItem>
                  {models
                    .filter((m) => m.is_enabled && m.model_type === 'embedding')
                    .map((m) => (
                      <SelectItem key={m.id} value={m.id}>
                        {m.name} ({m.model_id})
                      </SelectItem>
                    ))}
                </SelectContent>
              </Select>
            </Field>
            <Field>
              <FieldLabel>分块策略</FieldLabel>
              <Select value={newBaseStrategy} onValueChange={setNewBaseStrategy}>
                <SelectTrigger className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__default__">继承平台默认策略</SelectItem>
                  {CHUNK_STRATEGIES.map((s) => (
                    <SelectItem key={s.value} value={s.value}>
                      {s.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => setCreateBaseSpaceId(null)}>
                取消
              </Button>
              <Button type="submit" disabled={creatingBase || !newBaseName.trim()}>
                {creatingBase && <LoaderCircle className="size-3.5 animate-spin" />}
                创建知识库
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>

      <DocumentViewerDialog target={viewerTarget} onClose={() => setViewerTarget(null)} />
    </div>
  )
}

// ============================================================================
// Space Detail Pane
// ============================================================================

function SpaceDetailPane({
  space,
  models,
  onCreateBase,
  onDeleted,
  onUpdated,
}: {
  space: KbSpaceView
  models: Array<{ id: string; name: string; model_id: string; model_type: string; is_enabled: boolean }>
  onCreateBase: () => void
  onDeleted: () => void
  onUpdated: () => void
}) {
  const qc = useQueryClient()
  const canEdit = space.effective_role === 'admin'
  const [name, setName] = useState(space.name)
  const [desc, setDesc] = useState(space.description)
  const [rc, setRc] = useState<KbSpaceRetrievalConfig>(space.retrieval_config)
  const [saving, setSaving] = useState(false)
  const [deleteOpen, setDeleteOpen] = useState(false)

  useEffect(() => {
    setName(space.name)
    setDesc(space.description)
    setRc(space.retrieval_config || { default_mode: '', rerank_model_id: '', system_prompt_hint: '' })
  }, [space])

  const membersQ = useQuery({
    queryKey: ['kb-space-members', space.id],
    queryFn: () => knowledgeApi.listSpaceMembers(space.id),
  })

  const rerankModels = models.filter((m) => m.is_enabled && m.model_type === 'rerank')

  const handleSave = async (e: FormEvent) => {
    e.preventDefault()
    setSaving(true)
    try {
      await knowledgeApi.updateSpace(space.id, {
        name: name.trim(),
        description: desc.trim(),
        retrieval_config: rc,
      })
      toast.success('空间配置已保存并立即生效')
      onUpdated()
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setSaving(false)
    }
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <header className="flex flex-wrap items-center justify-between gap-3 border-b px-5 py-3.5">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <FolderTree className="size-4 text-primary" />
            <h2 className="truncate text-base font-semibold">{space.name}</h2>
            <Badge variant={canEdit ? 'default' : 'secondary'} className="text-[11px]">
              {canEdit ? '空间管理员' : '只读成员'}
            </Badge>
          </div>
          <p className="mt-0.5 text-xs text-muted-foreground">
            {space.base_count} 个知识库 · {space.doc_count} 篇文档 · {space.member_count} 名成员
          </p>
        </div>
        <div className="flex items-center gap-2">
          {canEdit && (
            <>
              <Button size="sm" onClick={onCreateBase} data-testid="kb-space-add-base-btn">
                <Plus className="size-3.5" /> 新建知识库
              </Button>
              <Button size="sm" variant="destructive" onClick={() => setDeleteOpen(true)}>
                <Trash2 className="size-3.5" /> 删除空间
              </Button>
            </>
          )}
        </div>
      </header>

      <Tabs defaultValue="config" className="flex min-h-0 flex-1 flex-col overflow-hidden px-5 pt-3">
        <TabsList className="w-fit">
          <TabsTrigger value="config" className="gap-1.5 text-xs">
            <Settings2 className="size-3.5" /> 空间与检索配置
          </TabsTrigger>
          <TabsTrigger value="members" className="gap-1.5 text-xs">
            <Users className="size-3.5" /> 空间成员 ({membersQ.data?.length ?? space.member_count})
          </TabsTrigger>
        </TabsList>

        <TabsContent value="config" className="mt-4 flex-1 overflow-auto pb-16">
          <form onSubmit={handleSave} className="flex max-w-2xl flex-col gap-5">
            <Field>
              <FieldLabel>空间名称</FieldLabel>
              <Input disabled={!canEdit} value={name} onChange={(e) => setName(e.target.value)} />
            </Field>
            <Field>
              <FieldLabel>空间描述</FieldLabel>
              <Textarea disabled={!canEdit} rows={2} value={desc} onChange={(e) => setDesc(e.target.value)} />
            </Field>

            <div className="rounded-xl border p-4">
              <h3 className="mb-3 text-sm font-semibold">空间级本地检索偏好（即时生效，零远端同步）</h3>
              <FieldGroup className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                <Field>
                  <FieldLabel>默认检索模式</FieldLabel>
                  <Select
                    disabled={!canEdit}
                    value={rc.default_mode || NONE_VAL}
                    onValueChange={(v) => setRc({ ...rc, default_mode: v === NONE_VAL ? '' : v })}
                  >
                    <SelectTrigger className="w-full">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value={NONE_VAL}>沿用平台默认（混合）</SelectItem>
                      <SelectItem value="hybrid">混合检索（向量 + BM25）</SelectItem>
                      <SelectItem value="semantic">纯语义向量</SelectItem>
                      <SelectItem value="keyword">纯中文 BM25</SelectItem>
                    </SelectContent>
                  </Select>
                </Field>
                <Field>
                  <FieldLabel>空间专属 Rerank 模型</FieldLabel>
                  <Select
                    disabled={!canEdit}
                    value={rc.rerank_model_id || NONE_VAL}
                    onValueChange={(v) => setRc({ ...rc, rerank_model_id: v === NONE_VAL ? '' : v })}
                  >
                    <SelectTrigger className="w-full">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value={NONE_VAL}>沿用平台默认</SelectItem>
                      {rerankModels.map((m) => (
                        <SelectItem key={m.id} value={m.id}>
                          {m.name}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </Field>
                <Field>
                  <FieldLabel>返回条数 Top-K 覆写</FieldLabel>
                  <Input
                    disabled={!canEdit}
                    type="number"
                    min={1}
                    max={30}
                    placeholder="留空沿用默认"
                    value={rc.top_k ?? ''}
                    onChange={(e) => setRc({ ...rc, top_k: e.target.value ? Number(e.target.value) : null })}
                  />
                </Field>
                <Field>
                  <FieldLabel>Rerank 阈值覆写（0~1）</FieldLabel>
                  <Input
                    disabled={!canEdit}
                    type="number"
                    step="0.05"
                    min={0}
                    max={1}
                    placeholder="留空沿用默认"
                    value={rc.rerank_threshold ?? ''}
                    onChange={(e) =>
                      setRc({ ...rc, rerank_threshold: e.target.value ? Number(e.target.value) : null })
                    }
                  />
                </Field>
              </FieldGroup>
            </div>

            {canEdit && (
              <div className="flex justify-end">
                <Button type="submit" disabled={saving}>
                  {saving ? <LoaderCircle className="size-3.5 animate-spin" /> : <Save className="size-3.5" />}
                  保存空间设置
                </Button>
              </div>
            )}
          </form>
        </TabsContent>

        <TabsContent value="members" className="mt-4 flex-1 overflow-auto pb-16">
          <MemberEditor
            members={membersQ.data || []}
            loading={membersQ.isPending}
            canEdit={canEdit}
            hint="空间成员角色会自动向下继承到该空间内的所有知识库（超级管理员始终拥有全部管理权限）。"
            onSave={async (next) => {
              await knowledgeApi.updateSpaceMembers(space.id, next)
              void qc.invalidateQueries({ queryKey: ['kb-space-members', space.id] })
              onUpdated()
            }}
          />
        </TabsContent>
      </Tabs>

      <AlertDialog open={deleteOpen} onOpenChange={setDeleteOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>确认删除知识空间「{space.name}」？</AlertDialogTitle>
            <AlertDialogDescription>
              将级联删除该空间下全部知识库、原文件、内嵌图片、分块与向量索引，此操作不可恢复。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <AlertDialogAction
              className="bg-destructive text-destructive-foreground hover:bg-destructive/90"
              onClick={async () => {
                try {
                  await knowledgeApi.deleteSpace(space.id)
                  toast.success('知识空间已删除')
                  onDeleted()
                } catch (e) {
                  toast.error((e as Error).message)
                }
              }}
            >
              确认永久删除
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  )
}

// ============================================================================
// Base Detail Pane (Documents + Config + Members)
// ============================================================================

function BaseDetailPane({
  kbId,
  spaceId: _spaceId,
  spaces,
  tree,
  models,
  onOpenDoc,
  onFoldersUploaded,
  onDeleted,
  onUpdated,
}: {
  kbId: string
  spaceId: string
  spaces: KbSpaceView[]
  tree: Array<{ id: string; name: string; bases: Array<{ id: string; name: string; space_id: string }> }>
  models: Array<{
    id: string
    name: string
    model_id: string
    model_type: string
    supports_images?: boolean
    is_enabled: boolean
  }>
  onOpenDoc: (doc: KbDocumentRecord) => void
  onFoldersUploaded?: (folderPaths: string[]) => void
  onDeleted: () => void
  onUpdated: () => void
}) {
  const qc = useQueryClient()
  const fileInputRef = useRef<HTMLInputElement | null>(null)
  const folderInputRef = useRef<HTMLInputElement | null>(null)

  const baseQ = useQuery({
    queryKey: ['kb-base-detail', kbId],
    queryFn: () => knowledgeApi.getBase(kbId),
  })
  const docsQ = useQuery({
    queryKey: ['kb-base-docs', kbId],
    queryFn: () => knowledgeApi.listDocuments(kbId),
    refetchInterval: (q) => {
      const list = q.state.data || []
      return list.some((d) => ['pending', 'processing', 'finalizing'].includes(d.parse_status))
        ? 2500
        : false
    },
  })
  const membersQ = useQuery({
    queryKey: ['kb-base-members', kbId],
    queryFn: () => knowledgeApi.listBaseMembers(kbId),
  })

  const [docFilter, setDocFilter] = useState('')
  const [viewMode, setViewMode] = useState<'tree' | 'list'>('tree')
  const [expandedFolders, setExpandedFolders] = useState<Set<string>>(() => new Set())
  const [autoExpandedKb, setAutoExpandedKb] = useState<string | null>(null)
  const [selectedDocIds, setSelectedDocIds] = useState<string[]>([])
  const [uploading, setUploading] = useState(false)
  const [uploadProgress, setUploadProgress] = useState<{ done: number; total: number } | null>(null)
  const [dragOver, setDragOver] = useState(false)
  const [moveDocsOpen, setMoveDocsOpen] = useState(false)
  const [moveTargetKbId, setMoveTargetKbId] = useState('')
  const [deleteBaseOpen, setDeleteBaseOpen] = useState(false)
  const [rebuildModalOpen, setRebuildModalOpen] = useState(false)
  const [rebuildEmbModelId, setRebuildEmbModelId] = useState('')

  // 配置表单状态
  const [cfgName, setCfgName] = useState('')
  const [cfgDesc, setCfgDesc] = useState('')
  const [cfgVlm, setCfgVlm] = useState('')
  const [cfgSum, setCfgSum] = useState('')
  const [cfgObj, setCfgObj] = useState<KbBaseConfig | null>(null)
  const [savingCfg, setSavingCfg] = useState(false)
  const [moveSpaceTarget, setMoveSpaceTarget] = useState('')

  const base = baseQ.data
  const docs = docsQ.data || []
  const canEdit = base?.effective_role === 'admin'

  useEffect(() => {
    setSelectedDocIds([])
    setExpandedFolders(new Set())
    setAutoExpandedKb(null)
  }, [kbId])

  useEffect(() => {
    if (!base) return
    setCfgName(base.name)
    setCfgDesc(base.description)
    setCfgVlm(base.vlm_model_id)
    setCfgSum(base.summary_model_id)
    setCfgObj({
      chunk_strategy: base.config.chunk_strategy || 'auto',
      heading_max_level: base.config.heading_max_level || 6,
      separators: base.config.separators?.length ? base.config.separators : [...DEFAULT_SEPARATORS],
      chunk_size: base.config.chunk_size,
      chunk_overlap: base.config.chunk_overlap,
      parent_child_enabled: base.config.parent_child_enabled,
      parent_chunk_size: base.config.parent_chunk_size,
      vlm_enabled: base.config.vlm_enabled,
      summary_enabled: base.config.summary_enabled,
    })
    setRebuildEmbModelId(base.embedding_model_id)
    setMoveSpaceTarget(base.space_id)
  }, [base])

  const filteredDocs = useMemo(() => {
    const q = docFilter.trim().toLowerCase()
    if (!q) return docs
    return docs.filter(
      (d) =>
        d.file_name.toLowerCase().includes(q) ||
        d.relative_path.toLowerCase().includes(q) ||
        d.parse_status.toLowerCase().includes(q),
    )
  }, [docs, docFilter])

  const docTree = useMemo(() => buildScopeFileTree(docs), [docs])
  const hasFolders = docTree.folders.length > 0
  // 首次进入含目录的知识库时默认展开顶层目录，直观呈现文件夹层级
  useEffect(() => {
    if (autoExpandedKb === kbId || !docTree.folders.length) return
    setExpandedFolders(new Set(docTree.folders.map((f) => `folder:${f.path}`)))
    setAutoExpandedKb(kbId)
  }, [kbId, autoExpandedKb, docTree.folders])
  const filteredDocTree = useMemo(
    () => filterScopeFileTree(docTree, docFilter),
    [docTree, docFilter],
  )
  const visibleTreeRows = useMemo(
    () => flattenScopeFiles(filteredDocTree, expandedFolders, Boolean(docFilter.trim())),
    [filteredDocTree, expandedFolders, docFilter],
  )
  const toggleFolderKey = (key: string) => {
    setExpandedFolders((prev) => {
      const next = new Set(prev)
      if (next.has(key)) next.delete(key)
      else next.add(key)
      return next
    })
  }

  const allOtherBases = useMemo(
    () =>
      tree.flatMap((sp) =>
        sp.bases
          .filter((b) => b.id !== kbId)
          .map((b) => ({ id: b.id, label: `${sp.name} / ${b.name}` })),
      ),
    [tree, kbId],
  )

  const handleUploadItems = async (items: DroppedFileItem[]) => {
    if (!items.length) return
    setUploading(true)
    setUploadProgress({ done: 0, total: items.length })
    let ok = 0
    let failed = 0
    const uploadedFolderPaths = new Set<string>()
    for (let i = 0; i < items.length; i += 1) {
      const { file, relativePath } = items[i]
      const cleanRel = relativePath.replaceAll('\\', '/')
      try {
        await knowledgeApi.uploadDocument(kbId, file, cleanRel)
        ok += 1
        const parts = cleanRel.split('/').filter(Boolean)
        for (let d = 0; d < parts.length - 1; d += 1) {
          uploadedFolderPaths.add(parts.slice(0, d + 1).join('/'))
        }
      } catch (e) {
        failed += 1
        toast.error(`${file.name}：${(e as Error).message}`)
      }
      setUploadProgress({ done: i + 1, total: items.length })
    }
    setUploading(false)
    setUploadProgress(null)
    if (ok > 0) {
      toast.success(`已上传 ${ok} 个文件，后台正在解析入库`)
      if (uploadedFolderPaths.size > 0) {
        setExpandedFolders((prev) => {
          const next = new Set(prev)
          for (const p of uploadedFolderPaths) next.add(`folder:${p}`)
          return next
        })
        onFoldersUploaded?.(Array.from(uploadedFolderPaths))
      }
      void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
      onUpdated()
    } else if (failed === 0) {
      toast.info('未选择有效文件')
    }
  }

  const handleUploadList = async (files: FileList | File[]) => {
    const items: DroppedFileItem[] = Array.from(files).map((file) => ({
      file,
      relativePath: (file as File & { webkitRelativePath?: string }).webkitRelativePath || file.name,
    }))
    await handleUploadItems(items)
  }

  const handleDrop = async (e: DragEvent) => {
    e.preventDefault()
    setDragOver(false)
    if (!canEdit) return
    const dropped = await extractDroppedItems(e.dataTransfer)
    if (dropped.length) void handleUploadItems(dropped)
  }

  const chunkingChanged = useMemo(() => {
    if (!base || !cfgObj) return false
    const orig = base.config
    return (
      (orig.chunk_strategy || 'auto') !== (cfgObj.chunk_strategy || 'auto') ||
      (orig.heading_max_level || 6) !== (cfgObj.heading_max_level || 6) ||
      orig.chunk_size !== cfgObj.chunk_size ||
      orig.chunk_overlap !== cfgObj.chunk_overlap ||
      orig.parent_child_enabled !== cfgObj.parent_child_enabled ||
      orig.parent_chunk_size !== cfgObj.parent_chunk_size ||
      JSON.stringify(orig.separators || []) !== JSON.stringify(cfgObj.separators || [])
    )
  }, [base, cfgObj])

  const saveBaseConfig = async (rebuildAfter: boolean) => {
    if (!base || !cfgObj) return
    setSavingCfg(true)
    try {
      await knowledgeApi.updateBase(kbId, {
        name: cfgName.trim(),
        description: cfgDesc.trim(),
        vlm_model_id: cfgVlm,
        summary_model_id: cfgSum,
        config: cfgObj,
      })
      if (rebuildAfter && docs.length > 0) {
        const res = await knowledgeApi.rebuildBase(kbId)
        toast.success(`知识库配置已保存，${res.message}`)
        void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
      } else {
        toast.success(
          chunkingChanged && docs.length > 0
            ? '知识库配置已保存（已有文档需重建索引后生效）'
            : '知识库配置已保存',
        )
      }
      void qc.invalidateQueries({ queryKey: ['kb-base-detail', kbId] })
      onUpdated()
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setSavingCfg(false)
    }
  }

  const handleSaveBaseConfig = async (e: FormEvent) => {
    e.preventDefault()
    await saveBaseConfig(chunkingChanged && docs.length > 0)
  }

  if (baseQ.isPending || !base) {
    return (
      <div className="flex flex-1 items-center justify-center gap-2 text-sm text-muted-foreground">
        <LoaderCircle className="size-4 animate-spin" /> 加载知识库详情…
      </div>
    )
  }

  const embModel = models.find((m) => m.id === base.embedding_model_id)
  const embeddingModels = models.filter((m) => m.is_enabled && m.model_type === 'embedding')
  const chatModels = models.filter((m) => m.is_enabled && m.model_type === 'chat')
  const vlmModels = chatModels.filter((m) => m.supports_images)

  const toggleDocSelect = (id: string, checked: boolean) => {
    setSelectedDocIds((prev) => (checked ? [...new Set([...prev, id])] : prev.filter((x) => x !== id)))
  }

  return (
    <div
      className={cn('relative flex min-h-0 flex-1 flex-col overflow-hidden', dragOver && 'ring-2 ring-primary/50')}
      onDragOver={(e) => {
        if (!canEdit) return
        e.preventDefault()
        setDragOver(true)
      }}
      onDragLeave={() => setDragOver(false)}
      onDrop={handleDrop}
    >
      {dragOver && (
        <div className="pointer-events-none absolute inset-2 z-20 flex items-center justify-center rounded-xl border-2 border-dashed border-primary bg-background/90 text-sm font-medium text-primary">
          松开以上传文档至「{base.name}」
        </div>
      )}

      <header className="flex flex-wrap items-center justify-between gap-3 border-b px-5 py-3.5">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <Database className="size-4 text-primary" />
            <h2 className="truncate text-base font-semibold">{base.name}</h2>
            <Badge variant="outline" className="text-[11px] font-normal">
              {base.space_name}
            </Badge>
            <Badge variant="secondary" className="font-mono text-[11px] font-normal">
              {base.embedding_model_id
                ? `${embModel?.name || 'Embedding'}${base.embedding_dim > 0 ? ` (${base.embedding_dim}d)` : ''}`
                : '纯 BM25 关键词模式'}
            </Badge>
          </div>
          {base.description && <p className="mt-0.5 truncate text-xs text-muted-foreground">{base.description}</p>}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {canEdit && (
            <>
              <input
                ref={fileInputRef}
                type="file"
                multiple
                className="hidden"
                onChange={(e) => {
                  if (e.target.files) void handleUploadList(e.target.files)
                  e.target.value = ''
                }}
              />
              <input
                ref={folderInputRef}
                type="file"
                multiple
                {...({ webkitdirectory: '', directory: '' } as Record<string, string>)}
                className="hidden"
                data-testid="kb-folder-upload-input"
                onChange={(e) => {
                  if (e.target.files) void handleUploadList(e.target.files)
                  e.target.value = ''
                }}
              />
              <Button
                size="sm"
                disabled={uploading}
                onClick={() => fileInputRef.current?.click()}
                data-testid="kb-upload-file-btn"
              >
                {uploading ? <LoaderCircle className="size-3.5 animate-spin" /> : <Upload className="size-3.5" />}
                {uploading && uploadProgress && uploadProgress.total > 1
                  ? `上传中 ${uploadProgress.done}/${uploadProgress.total}`
                  : '上传文件'}
              </Button>
              <Button
                size="sm"
                variant="outline"
                disabled={uploading}
                onClick={() => folderInputRef.current?.click()}
                data-testid="kb-upload-folder-btn"
              >
                <FolderPlus className="size-3.5" /> 上传文件夹
              </Button>
            </>
          )}
        </div>
      </header>

      <Tabs defaultValue="docs" className="flex min-h-0 flex-1 flex-col overflow-hidden px-5 pt-3">
        <TabsList className="w-fit">
          <TabsTrigger value="docs" className="gap-1.5 text-xs">
            <FileText className="size-3.5" /> 文档管理 ({docs.length})
          </TabsTrigger>
          <TabsTrigger value="config" className="gap-1.5 text-xs">
            <Settings2 className="size-3.5" /> 知识库配置
          </TabsTrigger>
          <TabsTrigger value="members" className="gap-1.5 text-xs">
            <Users className="size-3.5" /> 成员权限 ({membersQ.data?.length ?? base.member_count})
          </TabsTrigger>
        </TabsList>

        {/* 文档列表 Tab */}
        <TabsContent value="docs" className="mt-3 flex min-h-0 flex-1 flex-col gap-3 overflow-hidden pb-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="relative w-64">
              <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
              <Input
                value={docFilter}
                onChange={(e) => setDocFilter(e.target.value)}
                placeholder="搜索文件名或目录路径…"
                className="h-8 pl-8 text-xs"
              />
            </div>

            <div className="flex flex-wrap items-center gap-1.5">
              {canEdit && selectedDocIds.length > 0 && (
                <>
                  <Badge variant="secondary" className="text-xs">
                    已选 {selectedDocIds.length} 篇
                  </Badge>
                  <Button
                    size="xs"
                    variant="outline"
                    onClick={async () => {
                      const res = await knowledgeApi.stopDocuments(selectedDocIds)
                      toast.success(`已停止 ${res.stopped} 个解析任务`)
                      void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
                    }}
                  >
                    <Square className="size-3" /> 停止解析
                  </Button>
                  {allOtherBases.length > 0 && (
                    <Button size="xs" variant="outline" onClick={() => setMoveDocsOpen(true)}>
                      <ArrowRightLeft className="size-3" /> 移动至其他库
                    </Button>
                  )}
                  <Button
                    size="xs"
                    variant="destructive"
                    onClick={async () => {
                      for (const id of selectedDocIds) {
                        await knowledgeApi.deleteDocument(id)
                      }
                      toast.success(`已删除 ${selectedDocIds.length} 篇文档`)
                      setSelectedDocIds([])
                      void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
                      onUpdated()
                    }}
                  >
                    <Trash2 className="size-3" /> 批量删除
                  </Button>
                </>
              )}
              {hasFolders && (
                <div className="flex items-center rounded-md border p-0.5 text-xs">
                  <button
                    type="button"
                    className={cn(
                      'inline-flex items-center gap-1 rounded px-2 py-0.5 transition-colors',
                      viewMode === 'tree'
                        ? 'bg-primary text-primary-foreground'
                        : 'text-muted-foreground hover:text-foreground',
                    )}
                    onClick={() => setViewMode('tree')}
                  >
                    <FolderTree className="size-3" /> 目录树
                  </button>
                  <button
                    type="button"
                    className={cn(
                      'inline-flex items-center gap-1 rounded px-2 py-0.5 transition-colors',
                      viewMode === 'list'
                        ? 'bg-primary text-primary-foreground'
                        : 'text-muted-foreground hover:text-foreground',
                    )}
                    onClick={() => setViewMode('list')}
                  >
                    <List className="size-3" /> 平铺
                  </button>
                </div>
              )}
              {hasFolders && viewMode === 'tree' && !docFilter.trim() && (
                <Button
                  size="xs"
                  variant="ghost"
                  onClick={() => {
                    const all = collectAllFolderKeys(docTree)
                    setExpandedFolders((prev) => (prev.size >= all.length ? new Set() : new Set(all)))
                  }}
                >
                  {expandedFolders.size > 0 ? '全部折叠' : '全部展开'}
                </Button>
              )}
              <Button
                size="xs"
                variant="ghost"
                onClick={() => void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })}
              >
                <RefreshCw className="size-3.5" /> 刷新
              </Button>
            </div>
          </div>

          <div className="min-h-0 flex-1 overflow-auto rounded-xl border">
            <Table>
              <TableHeader>
                <TableRow>
                  {canEdit && (
                    <TableHead className="w-9">
                      <Checkbox
                        checked={filteredDocs.length > 0 && selectedDocIds.length === filteredDocs.length}
                        onCheckedChange={(v) =>
                          setSelectedDocIds(v ? filteredDocs.map((d) => d.id) : [])
                        }
                      />
                    </TableHead>
                  )}
                  <TableHead>文档路径</TableHead>
                  <TableHead className="w-36">解析状态</TableHead>
                  <TableHead className="w-24 text-right">分块 / 图</TableHead>
                  <TableHead className="w-24 text-right">大小</TableHead>
                  <TableHead className="w-40 text-right">操作</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {docsQ.isPending ? (
                  <TableRow>
                    <TableCell colSpan={canEdit ? 6 : 5} className="py-12 text-center text-xs text-muted-foreground">
                      <LoaderCircle className="mr-1.5 inline size-4 animate-spin" /> 加载文档…
                    </TableCell>
                  </TableRow>
                ) : filteredDocs.length === 0 ? (
                  <TableRow>
                    <TableCell colSpan={canEdit ? 6 : 5} className="py-14 text-center">
                      <div className="flex flex-col items-center gap-2 text-xs text-muted-foreground">
                        <FolderOpen className="size-8 opacity-40" />
                        <p>
                          暂无文档。支持拖拽或上传 PDF / DOCX / XLSX / PPTX / Markdown / TXT / CSV / 图片等格式。
                        </p>
                      </div>
                    </TableCell>
                  </TableRow>
                ) : hasFolders && viewMode === 'tree' ? (
                  visibleTreeRows.length === 0 ? (
                    <TableRow>
                      <TableCell colSpan={canEdit ? 6 : 5} className="py-12 text-center text-xs text-muted-foreground">
                        没有匹配的目录或文件
                      </TableCell>
                    </TableRow>
                  ) : (
                    visibleTreeRows.map((row) => {
                      if (row.kind === 'folder') {
                        const isOpen = Boolean(docFilter.trim()) || expandedFolders.has(row.key)
                        const folderIds = collectFolderDocIds(row.folder)
                        const selectedInFolder = folderIds.filter((id) => selectedDocIds.includes(id)).length
                        const folderChecked: boolean | 'indeterminate' =
                          folderIds.length > 0 && selectedInFolder === folderIds.length
                            ? true
                            : selectedInFolder > 0
                              ? 'indeterminate'
                              : false
                        return (
                          <TableRow key={row.key} className="bg-muted/20 hover:bg-muted/40">
                            {canEdit && (
                              <TableCell>
                                <Checkbox
                                  checked={folderChecked}
                                  aria-label={`选择目录 ${row.folder.name}`}
                                  onCheckedChange={(v) => {
                                    if (v) {
                                      setSelectedDocIds((prev) => [...new Set([...prev, ...folderIds])])
                                    } else {
                                      const removeSet = new Set(folderIds)
                                      setSelectedDocIds((prev) => prev.filter((id) => !removeSet.has(id)))
                                    }
                                  }}
                                />
                              </TableCell>
                            )}
                            <TableCell colSpan={5}>
                              <button
                                type="button"
                                className="flex w-full items-center gap-1.5 text-left text-xs font-medium"
                                style={{ paddingLeft: row.depth * 18 }}
                                onClick={() => toggleFolderKey(row.key)}
                              >
                                <ChevronRight
                                  className={cn(
                                    'size-3.5 shrink-0 text-muted-foreground transition-transform',
                                    isOpen && 'rotate-90',
                                  )}
                                />
                                <FolderIcon name={row.folder.name} open={isOpen} className="size-4 shrink-0" />
                                <span className="truncate" title={row.folder.path}>
                                  {row.folder.name}
                                </span>
                                <Badge variant="secondary" className="ml-1 font-mono text-[10px] font-normal">
                                  {row.folder.fileCount}
                                </Badge>
                              </button>
                            </TableCell>
                          </TableRow>
                        )
                      }
                      const d = row.doc
                      const isRunning = ['pending', 'processing', 'finalizing'].includes(d.parse_status)
                      return (
                        <TableRow key={d.id}>
                          {canEdit && (
                            <TableCell>
                              <Checkbox
                                checked={selectedDocIds.includes(d.id)}
                                onCheckedChange={(v) => toggleDocSelect(d.id, Boolean(v))}
                              />
                            </TableCell>
                          )}
                          <TableCell>
                            <button
                              type="button"
                              className="flex max-w-md items-start gap-2 text-left hover:text-primary"
                              style={{ paddingLeft: row.depth * 18 }}
                              onClick={() => onOpenDoc(d)}
                            >
                              <FileIcon
                                fileName={d.file_name}
                                fileExt={d.file_ext}
                                className="mt-0.5 size-4 shrink-0"
                              />
                              <span className="flex min-w-0 flex-col">
                                <span className="truncate text-xs font-medium" title={d.relative_path || d.file_name}>
                                  {d.file_name}
                                </span>
                                {d.error_message ? (
                                  <span className="line-clamp-1 text-[11px] text-destructive" title={d.error_message}>
                                    {d.error_message}
                                  </span>
                                ) : d.summary ? (
                                  <span className="line-clamp-1 text-[11px] text-muted-foreground">{d.summary}</span>
                                ) : null}
                              </span>
                            </button>
                          </TableCell>
                          <TableCell>{statusBadge(d)}</TableCell>
                          <TableCell className="text-right font-mono text-xs text-muted-foreground">
                            {d.chunk_count} / {d.image_count}
                          </TableCell>
                          <TableCell className="text-right font-mono text-xs text-muted-foreground">
                            {formatFileSize(d.file_size)}
                          </TableCell>
                          <TableCell className="text-right">
                            <div className="flex items-center justify-end gap-1">
                              <Button
                                size="icon-xs"
                                variant="ghost"
                                title="预览与分块编辑"
                                onClick={() => onOpenDoc(d)}
                              >
                                <Eye className="size-3.5" />
                              </Button>
                              {canEdit && isRunning && (
                                <Button
                                  size="icon-xs"
                                  variant="ghost"
                                  title="停止解析"
                                  onClick={async () => {
                                    await knowledgeApi.stopDocuments([d.id])
                                    toast.info('已停止解析')
                                    void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
                                  }}
                                >
                                  <Square className="size-3" />
                                </Button>
                              )}
                              {canEdit && !isRunning && (
                                <Button
                                  size="icon-xs"
                                  variant="ghost"
                                  title="重新解析"
                                  onClick={async () => {
                                    await knowledgeApi.reparseDocument(d.id)
                                    toast.success('已重新排队解析')
                                    void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
                                  }}
                                >
                                  <RotateCcw className="size-3.5" />
                                </Button>
                              )}
                              {canEdit && (
                                <Button
                                  size="icon-xs"
                                  variant="ghost"
                                  className="text-destructive hover:text-destructive"
                                  title="删除文档"
                                  onClick={async () => {
                                    await knowledgeApi.deleteDocument(d.id)
                                    toast.success('文档已删除')
                                    void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
                                    onUpdated()
                                  }}
                                >
                                  <Trash2 className="size-3.5" />
                                </Button>
                              )}
                            </div>
                          </TableCell>
                        </TableRow>
                      )
                    })
                  )
                ) : (
                  filteredDocs.map((d) => {
                    const isRunning = ['pending', 'processing', 'finalizing'].includes(d.parse_status)
                    return (
                      <TableRow key={d.id}>
                        {canEdit && (
                          <TableCell>
                            <Checkbox
                              checked={selectedDocIds.includes(d.id)}
                              onCheckedChange={(v) => toggleDocSelect(d.id, Boolean(v))}
                            />
                          </TableCell>
                        )}
                        <TableCell>
                          <button
                            type="button"
                            className="flex max-w-md items-start gap-2 text-left hover:text-primary"
                            onClick={() => onOpenDoc(d)}
                          >
                            <FileIcon
                              fileName={d.file_name}
                              fileExt={d.file_ext}
                              className="mt-0.5 size-4 shrink-0"
                            />
                            <span className="flex min-w-0 flex-col">
                              <span className="truncate text-xs font-medium">{d.relative_path || d.file_name}</span>
                              {d.error_message ? (
                                <span className="line-clamp-1 text-[11px] text-destructive" title={d.error_message}>
                                  {d.error_message}
                                </span>
                              ) : d.summary ? (
                                <span className="line-clamp-1 text-[11px] text-muted-foreground">{d.summary}</span>
                              ) : null}
                            </span>
                          </button>
                        </TableCell>
                        <TableCell>{statusBadge(d)}</TableCell>
                        <TableCell className="text-right font-mono text-xs text-muted-foreground">
                          {d.chunk_count} / {d.image_count}
                        </TableCell>
                        <TableCell className="text-right font-mono text-xs text-muted-foreground">
                          {formatFileSize(d.file_size)}
                        </TableCell>
                        <TableCell className="text-right">
                          <div className="flex items-center justify-end gap-1">
                            <Button
                              size="icon-xs"
                              variant="ghost"
                              title="预览与分块编辑"
                              onClick={() => onOpenDoc(d)}
                            >
                              <Eye className="size-3.5" />
                            </Button>
                            {canEdit && isRunning && (
                              <Button
                                size="icon-xs"
                                variant="ghost"
                                title="停止解析"
                                onClick={async () => {
                                  await knowledgeApi.stopDocuments([d.id])
                                  toast.info('已停止解析')
                                  void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
                                }}
                              >
                                <Square className="size-3" />
                              </Button>
                            )}
                            {canEdit && !isRunning && (
                              <Button
                                size="icon-xs"
                                variant="ghost"
                                title="重新解析"
                                onClick={async () => {
                                  await knowledgeApi.reparseDocument(d.id)
                                  toast.success('已重新排队解析')
                                  void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
                                }}
                              >
                                <RotateCcw className="size-3.5" />
                              </Button>
                            )}
                            {canEdit && (
                              <Button
                                size="icon-xs"
                                variant="ghost"
                                className="text-destructive hover:text-destructive"
                                title="删除文档"
                                onClick={async () => {
                                  await knowledgeApi.deleteDocument(d.id)
                                  toast.success('文档已删除')
                                  void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
                                  onUpdated()
                                }}
                              >
                                <Trash2 className="size-3.5" />
                              </Button>
                            )}
                          </div>
                        </TableCell>
                      </TableRow>
                    )
                  })
                )}
              </TableBody>
            </Table>
          </div>
        </TabsContent>

        {/* 知识库配置 Tab */}
        <TabsContent value="config" className="mt-4 flex-1 overflow-auto pb-16">
          {cfgObj && (
            <div className="flex max-w-2xl flex-col gap-6">
              <form onSubmit={handleSaveBaseConfig} className="flex flex-col gap-4">
                <FieldGroup className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <Field>
                    <FieldLabel>知识库名称</FieldLabel>
                    <Input disabled={!canEdit} value={cfgName} onChange={(e) => setCfgName(e.target.value)} />
                  </Field>
                  <Field>
                    <FieldLabel>当前嵌入模型</FieldLabel>
                    <div className="flex items-center gap-2">
                      <Input
                        disabled
                        value={
                          base.embedding_model_id
                            ? `${embModel?.name || base.embedding_model_id}${base.embedding_dim > 0 ? ` (${base.embedding_dim}d)` : ''}`
                            : '未绑定（纯 BM25 模式）'
                        }
                      />
                      {canEdit && (
                        <Button type="button" variant="outline" size="sm" onClick={() => setRebuildModalOpen(true)}>
                          <RefreshCw className="size-3.5" /> 重建/换模型
                        </Button>
                      )}
                    </div>
                  </Field>
                </FieldGroup>

                <Field>
                  <FieldLabel>描述</FieldLabel>
                  <Textarea disabled={!canEdit} rows={2} value={cfgDesc} onChange={(e) => setCfgDesc(e.target.value)} />
                </Field>

                <FieldGroup className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <Field>
                    <FieldLabel>视觉理解模型（VLM）</FieldLabel>
                    <Select
                      disabled={!canEdit}
                      value={cfgVlm || NONE_VAL}
                      onValueChange={(v) => setCfgVlm(v === NONE_VAL ? '' : v)}
                    >
                      <SelectTrigger className="w-full">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={NONE_VAL}>不启用</SelectItem>
                        {vlmModels.map((m) => (
                          <SelectItem key={m.id} value={m.id}>
                            {m.name}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </Field>
                  <Field>
                    <FieldLabel>文档摘要模型（Summary）</FieldLabel>
                    <Select
                      disabled={!canEdit}
                      value={cfgSum || NONE_VAL}
                      onValueChange={(v) => setCfgSum(v === NONE_VAL ? '' : v)}
                    >
                      <SelectTrigger className="w-full">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={NONE_VAL}>不启用</SelectItem>
                        {chatModels.map((m) => (
                          <SelectItem key={m.id} value={m.id}>
                            {m.name}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </Field>
                </FieldGroup>

                <ChunkStrategyFields
                  disabled={!canEdit}
                  value={cfgObj}
                  onChange={(patch) => setCfgObj({ ...cfgObj, ...patch })}
                />

                <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                  <label className="flex items-center justify-between rounded-lg border px-3 py-2 text-xs">
                    <span>启用父子分块</span>
                    <Switch
                      disabled={!canEdit}
                      checked={cfgObj.parent_child_enabled}
                      onCheckedChange={(v) => setCfgObj({ ...cfgObj, parent_child_enabled: v })}
                    />
                  </label>
                  <label className="flex items-center justify-between rounded-lg border px-3 py-2 text-xs">
                    <span>启用 VLM 插图描述</span>
                    <Switch
                      disabled={!canEdit}
                      checked={cfgObj.vlm_enabled}
                      onCheckedChange={(v) => setCfgObj({ ...cfgObj, vlm_enabled: v })}
                    />
                  </label>
                  <label className="flex items-center justify-between rounded-lg border px-3 py-2 text-xs">
                    <span>生成文档摘要</span>
                    <Switch
                      disabled={!canEdit}
                      checked={cfgObj.summary_enabled}
                      onCheckedChange={(v) => setCfgObj({ ...cfgObj, summary_enabled: v })}
                    />
                  </label>
                </div>

                {chunkingChanged && docs.length > 0 && (
                  <p className="rounded-lg border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-900 dark:text-amber-200">
                    分块策略或切分参数已修改，库内已有 {docs.length} 篇文档需要重建索引才会按新策略重新切分。
                  </p>
                )}

                {canEdit && (
                  <div className="flex justify-end gap-2">
                    {chunkingChanged && docs.length > 0 && (
                      <Button
                        type="button"
                        variant="outline"
                        disabled={savingCfg}
                        onClick={() => void saveBaseConfig(false)}
                      >
                        仅保存
                      </Button>
                    )}
                    <Button type="submit" disabled={savingCfg} data-testid="kb-save-config-btn">
                      {savingCfg ? <LoaderCircle className="size-3.5 animate-spin" /> : <Save className="size-3.5" />}
                      {chunkingChanged && docs.length > 0 ? '保存并重建索引' : '保存配置'}
                    </Button>
                  </div>
                )}
              </form>

              {canEdit && (
                <Card className="border-destructive/30">
                  <CardContent className="flex flex-col gap-4 pt-4">
                    <div className="flex flex-wrap items-end gap-2">
                      <Field className="flex-1">
                        <FieldLabel>跨空间迁移知识库</FieldLabel>
                        <Select value={moveSpaceTarget} onValueChange={setMoveSpaceTarget}>
                          <SelectTrigger className="w-full">
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            {spaces
                              .filter((s) => s.effective_role === 'admin')
                              .map((s) => (
                                <SelectItem key={s.id} value={s.id}>
                                  {s.name}
                                </SelectItem>
                              ))}
                          </SelectContent>
                        </Select>
                      </Field>
                      <Button
                        type="button"
                        variant="outline"
                        disabled={!moveSpaceTarget || moveSpaceTarget === base.space_id}
                        onClick={async () => {
                          try {
                            await knowledgeApi.moveBase(kbId, moveSpaceTarget)
                            toast.success('知识库已迁移至目标空间')
                            void qc.invalidateQueries({ queryKey: ['kb-base-detail', kbId] })
                            onUpdated()
                          } catch (e) {
                            toast.error((e as Error).message)
                          }
                        }}
                      >
                        <ArrowRightLeft className="size-3.5" /> 迁移
                      </Button>
                    </div>

                    <div className="flex items-center justify-between border-t pt-3">
                      <div>
                        <p className="text-xs font-medium text-destructive">永久删除知识库</p>
                        <p className="text-[11px] text-muted-foreground">将清除库内所有原文件、图片资产、分块与索引。</p>
                      </div>
                      <Button variant="destructive" size="sm" onClick={() => setDeleteBaseOpen(true)}>
                        <Trash2 className="size-3.5" /> 删除知识库
                      </Button>
                    </div>
                  </CardContent>
                </Card>
              )}
            </div>
          )}
        </TabsContent>

        {/* 成员权限 Tab */}
        <TabsContent value="members" className="mt-4 flex-1 overflow-auto pb-16">
          <MemberEditor
            members={membersQ.data || []}
            loading={membersQ.isPending}
            canEdit={canEdit}
            hint="所属空间成员会自动继承对应角色；此处可额外为单个知识库授予只读或管理权限（取空间与库级最高权限）。"
            onSave={async (next) => {
              await knowledgeApi.updateBaseMembers(kbId, next)
              void qc.invalidateQueries({ queryKey: ['kb-base-members', kbId] })
              onUpdated()
            }}
          />
        </TabsContent>
      </Tabs>

      {/* 重建索引 / 更换嵌入模型弹窗 */}
      <Dialog open={rebuildModalOpen} onOpenChange={setRebuildModalOpen}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>重建知识库索引</DialogTitle>
            <DialogDescription>
              将对库内所有保留原文件的文档重新解析、切分并重建 pgvector 向量与 Tantivy BM25 索引。
            </DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-4">
            <Field>
              <FieldLabel>嵌入模型</FieldLabel>
              <Select
                value={rebuildEmbModelId || NONE_VAL}
                onValueChange={(v) => setRebuildEmbModelId(v === NONE_VAL ? '' : v)}
              >
                <SelectTrigger className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={NONE_VAL}>不绑定（纯 BM25 关键词检索）</SelectItem>
                  {embeddingModels.map((m) => (
                    <SelectItem key={m.id} value={m.id}>
                      {m.name} ({m.model_id})
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <FieldDescription>切换不同维度嵌入模型后将自动创建对应维度的部分 HNSW 索引。</FieldDescription>
            </Field>
            <div className="flex justify-end gap-2">
              <Button variant="outline" onClick={() => setRebuildModalOpen(false)}>
                取消
              </Button>
              <Button
                onClick={async () => {
                  try {
                    const res = await knowledgeApi.rebuildBase(kbId, rebuildEmbModelId)
                    toast.success(res.message)
                    setRebuildModalOpen(false)
                    void qc.invalidateQueries({ queryKey: ['kb-base-detail', kbId] })
                    void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
                  } catch (e) {
                    toast.error((e as Error).message)
                  }
                }}
              >
                开始重建索引
              </Button>
            </div>
          </div>
        </DialogContent>
      </Dialog>

      {/* 批量移动文档弹窗 */}
      <Dialog open={moveDocsOpen} onOpenChange={setMoveDocsOpen}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>移动 {selectedDocIds.length} 篇文档至其他知识库</DialogTitle>
            <DialogDescription>若目标知识库绑定的嵌入模型与当前库不同，移动后将自动触发后台重建向量。</DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-4">
            <Select value={moveTargetKbId} onValueChange={setMoveTargetKbId}>
              <SelectTrigger className="w-full">
                <SelectValue placeholder="选择目标知识库" />
              </SelectTrigger>
              <SelectContent>
                {allOtherBases.map((b) => (
                  <SelectItem key={b.id} value={b.id}>
                    {b.label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <div className="flex justify-end gap-2">
              <Button variant="outline" onClick={() => setMoveDocsOpen(false)}>
                取消
              </Button>
              <Button
                disabled={!moveTargetKbId}
                onClick={async () => {
                  try {
                    const res = await knowledgeApi.moveDocuments(selectedDocIds, moveTargetKbId)
                    toast.success(
                      res.reindexing
                        ? `已移动 ${res.moved} 篇文档，后台正在按目标库嵌入模型重建向量`
                        : `已移动 ${res.moved} 篇文档`,
                    )
                    setMoveDocsOpen(false)
                    setSelectedDocIds([])
                    void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
                    onUpdated()
                  } catch (e) {
                    toast.error((e as Error).message)
                  }
                }}
              >
                确认移动
              </Button>
            </div>
          </div>
        </DialogContent>
      </Dialog>

      {/* 删除知识库确认 */}
      <AlertDialog open={deleteBaseOpen} onOpenChange={setDeleteBaseOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>确认永久删除知识库「{base.name}」？</AlertDialogTitle>
            <AlertDialogDescription>库内全部文档、分块、修订历史及向量索引将被永久清除。</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <AlertDialogAction
              className="bg-destructive text-destructive-foreground hover:bg-destructive/90"
              onClick={async () => {
                try {
                  await knowledgeApi.deleteBase(kbId)
                  toast.success('知识库已删除')
                  onDeleted()
                } catch (e) {
                  toast.error((e as Error).message)
                }
              }}
            >
              确认永久删除
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  )
}

// ============================================================================
// Search Debug Pane
// ============================================================================

function SearchDebugPane({
  tree,
  onOpenViewer,
}: {
  tree: Array<{ id: string; name: string; bases: Array<{ id: string; name: string }> }>
  onOpenViewer: (t: DocumentViewerTarget) => void
}) {
  const [query, setQuery] = useState('')
  const [mode, setMode] = useState<'hybrid' | 'semantic' | 'keyword'>('hybrid')
  const [kbId, setKbId] = useState<string>('__all__')
  const [topK, setTopK] = useState(8)
  const [useRerank, setUseRerank] = useState(true)
  const [searching, setSearching] = useState(false)
  const [result, setResult] = useState<KbSearchResponse | null>(null)

  const allBases = tree.flatMap((sp) => sp.bases.map((b) => ({ id: b.id, label: `${sp.name} / ${b.name}` })))

  const handleSearch = async (e: FormEvent) => {
    e.preventDefault()
    if (!query.trim()) return
    setSearching(true)
    try {
      const res = await knowledgeApi.search({
        query: query.trim(),
        mode,
        kb_ids: kbId === '__all__' ? [] : [kbId],
        top_k: topK,
        use_rerank: useRerank,
      })
      setResult(res)
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setSearching(false)
    }
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <header className="border-b px-5 py-3.5">
        <h2 className="flex items-center gap-2 text-base font-semibold">
          <Sparkles className="size-4 text-primary" /> 混合检索调试台
        </h2>
        <p className="mt-0.5 text-xs text-muted-foreground">
          直接测试 pgvector 语义 + Tantivy 中文 BM25 双路召回、RRF 融合与 Rerank 精排效果，并一键跳转原文分块定位。
        </p>
      </header>

      <form onSubmit={handleSearch} className="flex flex-col gap-3 border-b bg-muted/20 px-5 py-3.5">
        <div className="flex flex-wrap items-center gap-2">
          <Input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="输入测试问题、错误码或中文术语…"
            className="min-w-64 flex-1"
            data-testid="kb-search-input"
          />
          <Button type="submit" disabled={searching || !query.trim()} data-testid="kb-search-submit">
            {searching ? <LoaderCircle className="size-4 animate-spin" /> : <Search className="size-4" />}
            检索
          </Button>
        </div>

        <div className="flex flex-wrap items-center gap-3 text-xs">
          <Select value={kbId} onValueChange={setKbId}>
            <SelectTrigger className="h-8 w-56 text-xs">
              <SelectValue placeholder="全部可见知识库" />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="__all__">全部可见知识库</SelectItem>
              {allBases.map((b) => (
                <SelectItem key={b.id} value={b.id}>
                  {b.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>

          <Select value={mode} onValueChange={(v) => setMode(v as 'hybrid' | 'semantic' | 'keyword')}>
            <SelectTrigger className="h-8 w-40 text-xs">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="hybrid">混合（Hybrid）</SelectItem>
              <SelectItem value="semantic">语义（pgvector）</SelectItem>
              <SelectItem value="keyword">关键词（BM25）</SelectItem>
            </SelectContent>
          </Select>

          <div className="flex items-center gap-1.5">
            <span className="text-muted-foreground">Top-K</span>
            <Input
              type="number"
              min={1}
              max={20}
              value={topK}
              onChange={(e) => setTopK(Number(e.target.value) || 8)}
              className="h-8 w-16 text-xs"
            />
          </div>

          <label className="flex items-center gap-1.5">
            <Switch checked={useRerank} onCheckedChange={setUseRerank} />
            <span>启用 Rerank</span>
          </label>
        </div>
      </form>

      <div className="flex-1 overflow-auto p-5 pb-16">
        {!result ? (
          <div className="py-16 text-center text-xs text-muted-foreground">
            输入查询词后点击「检索」查看实时召回分数与父子块上下文。
          </div>
        ) : (
          <div className="flex flex-col gap-3">
            <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
              <Badge variant="outline">实际模式: {result.mode_used}</Badge>
              <Badge variant="outline">候选: {result.total_candidates}</Badge>
              <Badge variant="outline">命中: {result.hits.length}</Badge>
              {result.rerank_used && <Badge variant="secondary">已执行 Rerank</Badge>}
              {result.degraded_reason && (
                <span className="text-amber-600 dark:text-amber-400">{result.degraded_reason}</span>
              )}
            </div>

            {result.hits.length === 0 ? (
              <div className="py-10 text-center text-sm text-muted-foreground">未命中任何分块</div>
            ) : (
              result.hits.map((h, idx) => (
                <Card key={h.ref} className="overflow-hidden">
                  <CardContent className="flex flex-col gap-2 pt-3">
                    <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Badge className="font-mono text-[10px]">#{idx + 1}</Badge>
                        <FileIcon fileName={h.file_name} className="size-4 shrink-0" />
                        <span className="font-medium">{h.file_name}</span>
                        <span className="text-muted-foreground">
                          {h.space_name} / {h.kb_name} · 分块 #{h.chunk_index}
                        </span>
                        {h.heading_path && (
                          <Badge variant="outline" className="max-w-64 truncate text-[10px] font-normal">
                            {h.heading_path}
                          </Badge>
                        )}
                      </div>
                      <div className="flex items-center gap-1.5">
                        <Badge variant="secondary" className="font-mono text-[10px]">
                          score {h.score.toFixed(4)}
                        </Badge>
                        {h.semantic_score != null && (
                          <Badge variant="outline" className="font-mono text-[10px]">
                            vec {h.semantic_score.toFixed(3)}
                          </Badge>
                        )}
                        {h.bm25_score != null && (
                          <Badge variant="outline" className="font-mono text-[10px]">
                            bm25 {h.bm25_score.toFixed(2)}
                          </Badge>
                        )}
                        {h.rerank_score != null && (
                          <Badge variant="outline" className="font-mono text-[10px]">
                            rerank {h.rerank_score.toFixed(3)}
                          </Badge>
                        )}
                        <Button
                          size="xs"
                          variant="outline"
                          onClick={() =>
                            onOpenViewer({
                              docId: h.doc_id,
                              chunkIndex: h.chunk_index,
                              pageNo: h.page_no,
                              charStart: h.char_start,
                              charEnd: h.char_end,
                              quote: h.snippet,
                              headingPath: h.heading_path,
                              initialTab: 'preview',
                              title: h.file_name,
                            })
                          }
                        >
                          <Eye className="size-3" /> 定位原文
                        </Button>
                      </div>
                    </div>
                    <p className="whitespace-pre-wrap rounded-lg bg-muted/35 p-2.5 text-xs leading-relaxed">
                      {h.snippet}
                    </p>
                  </CardContent>
                </Card>
              ))
            )}
          </div>
        )}
      </div>
    </div>
  )
}
