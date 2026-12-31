import {
  startTransition,
  useCallback,
  useDeferredValue,
  useEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent,
  type FormEvent,
} from 'react'
import { keepPreviousData, useInfiniteQuery, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  ArrowLeft,
  ArrowRightLeft,
  BookOpen,
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  ChevronsLeft,
  ChevronsRight,
  Clock,
  Code2,
  Database,
  Eye,
  FileText,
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
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Field, FieldDescription, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { useSidebar } from '@/components/ui/sidebar'
import { Switch } from '@/components/ui/switch'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Textarea } from '@/components/ui/textarea'
import { aiApi } from '@/features/ai/api'
import { cn } from '@/lib/utils'
import { knowledgeApi } from './api'
import { CHUNK_STRATEGIES, ChunkStrategyFields, DEFAULT_SEPARATORS } from './chunk-strategy-fields'
import { CodeKbPanel, type CodeJumpTarget } from './code-kb-panel'
import { VirtualizedDocumentTable, type DocTableTreeRow, type TableFolderMeta } from './doc-table'
import { KnowledgeExplorerTree, type ExplorerSelection } from './explorer-tree'
import { FileIcon } from './file-icon'
import { MemberEditor } from './member-editor'
import { buildScopeFileTree, flattenScopeFiles } from './scope-tree'
import {
  buildFolderTreeFromSummary,
  getActiveFolderPaths,
  KB_DOC_PAGE_SIZE,
  KB_DOC_PAGE_SIZES,
  useFolderDocsMap,
  useKbFolderSummary,
  type LazyFolderTreeNode,
} from './use-kb-docs'
import type {
  KbBaseConfig,
  KbBaseView,
  KbDocumentRecord,
  KbKind,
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
  const [codeJumpTarget, setCodeJumpTarget] = useState<CodeJumpTarget | null>(null)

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
  const [newBaseKind, setNewBaseKind] = useState<KbKind>('document')
  const [newBaseName, setNewBaseName] = useState('')
  const [newBaseDesc, setNewBaseDesc] = useState('')
  const [newBaseEmbModel, setNewBaseEmbModel] = useState<string>('__default__')
  const [newBaseStrategy, setNewBaseStrategy] = useState<string>('__default__')
  const [newCodeRepoUrl, setNewCodeRepoUrl] = useState('')
  const [newCodeBranch, setNewCodeBranch] = useState('main')
  const [newCodeCredId, setNewCodeCredId] = useState<string>(NONE_VAL)
  const [newCodeProjectId, setNewCodeProjectId] = useState<string>(NONE_VAL)
  const [newCodeSubpath, setNewCodeSubpath] = useState('')
  const [newCodeExcludes, setNewCodeExcludes] = useState('')
  const [newCodeSyncNow, setNewCodeSyncNow] = useState(true)
  const [newCodeBranches, setNewCodeBranches] = useState<string[]>([])
  const [fetchingNewBranches, setFetchingNewBranches] = useState(false)
  const [creatingBase, setCreatingBase] = useState(false)

  const codeProjectsQ = useQuery({
    queryKey: ['kb-code-projects'],
    queryFn: knowledgeApi.codeListProjects,
    enabled: Boolean(createBaseSpaceId) && newBaseKind === 'code_repo',
    staleTime: 60_000,
  })
  const codeCredsQ = useQuery({
    queryKey: ['kb-code-creds'],
    queryFn: knowledgeApi.codeListGitCredentials,
    enabled: Boolean(createBaseSpaceId) && newBaseKind === 'code_repo',
    staleTime: 60_000,
  })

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

  const resetCreateBaseModal = () => {
    setCreateBaseSpaceId(null)
    setNewBaseKind('document')
    setNewBaseName('')
    setNewBaseDesc('')
    setNewBaseEmbModel('__default__')
    setNewBaseStrategy('__default__')
    setNewCodeRepoUrl('')
    setNewCodeBranch('main')
    setNewCodeCredId(NONE_VAL)
    setNewCodeProjectId(NONE_VAL)
    setNewCodeSubpath('')
    setNewCodeExcludes('')
    setNewCodeSyncNow(true)
    setNewCodeBranches([])
  }

  const handleFetchNewCodeBranches = async () => {
    if (!newCodeRepoUrl.trim()) {
      toast.warning('请先填写 Git 仓库地址')
      return
    }
    setFetchingNewBranches(true)
    try {
      const res = await knowledgeApi.codeQueryBranches({
        repo_url: newCodeRepoUrl.trim(),
        git_credential_id: newCodeCredId === NONE_VAL ? '' : newCodeCredId,
        project_id: newCodeProjectId === NONE_VAL ? '' : newCodeProjectId,
      })
      const list = res.branches || []
      setNewCodeBranches(list)
      if (list.length > 0 && !list.includes(newCodeBranch)) {
        setNewCodeBranch(
          res.default_branch && list.includes(res.default_branch) ? res.default_branch : list[0],
        )
      }
      toast.success(`已获取 ${list.length} 个远端分支`)
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setFetchingNewBranches(false)
    }
  }

  const handleCreateBase = async (e: FormEvent) => {
    e.preventDefault()
    if (!createBaseSpaceId || !newBaseName.trim()) return
    if (newBaseKind === 'code_repo' && !newCodeRepoUrl.trim()) {
      toast.warning('请填写代码仓库地址')
      return
    }
    setCreatingBase(true)
    try {
      const codeProjects = codeProjectsQ.data || []
      const linkedProj = codeProjects.find((p) => p.id === newCodeProjectId)
      const created = await knowledgeApi.createBase({
        space_id: createBaseSpaceId,
        name: newBaseName.trim(),
        description: newBaseDesc.trim(),
        kb_kind: newBaseKind,
        ...(newBaseKind === 'code_repo'
          ? {
              code_repo: {
                repo_url: newCodeRepoUrl.trim(),
                branch: newCodeBranch.trim() || 'main',
                git_credential_id: newCodeCredId === NONE_VAL ? '' : newCodeCredId,
                linked_project_id: newCodeProjectId === NONE_VAL ? '' : newCodeProjectId,
                linked_project_name: linkedProj?.name || '',
                subpath: newCodeSubpath.trim(),
                exclude_globs: newCodeExcludes
                  .split(/[\n,]/)
                  .map((s) => s.trim())
                  .filter(Boolean),
              },
            }
          : {
              ...(newBaseEmbModel === '__default__'
                ? {}
                : { embedding_model_id: newBaseEmbModel === NONE_VAL ? '' : newBaseEmbModel }),
              ...(newBaseStrategy === '__default__'
                ? {}
                : { config: { chunk_strategy: newBaseStrategy } }),
            }),
      })
      if (newBaseKind === 'code_repo' && newCodeSyncNow) {
        try {
          await knowledgeApi.codeSync(created.id)
          toast.success(`代码知识库「${created.name}」已创建，正在后台同步与索引`)
        } catch {
          toast.success(`代码知识库「${created.name}」已创建`)
        }
      } else {
        toast.success(`知识库「${created.name}」已创建`)
      }
      qc.setQueryData(['kb-tree'], (old: typeof tree | undefined) =>
        (old || []).map((sp) =>
          sp.id === createBaseSpaceId
            ? {
                ...sp,
                bases: [
                  ...sp.bases,
                  {
                    id: created.id,
                    space_id: created.space_id,
                    name: created.name,
                    description: created.description,
                    kb_kind: created.kb_kind ?? newBaseKind,
                    code_repo: created.code_repo ?? null,
                    effective_role: created.effective_role,
                    embedding_model_id: created.embedding_model_id,
                    embedding_dim: created.embedding_dim,
                    doc_count: created.doc_count,
                    chunk_count: created.chunk_count,
                  },
                ],
              }
            : sp,
        ),
      )
      expandKeys(`space:${createBaseSpaceId}`, `kb:${created.id}`)
      setSelected({ kind: 'kb', id: created.id, spaceId: createBaseSpaceId })
      resetCreateBaseModal()
      refreshTree()
    } catch (err) {
      toast.error((err as Error).message)
    } finally {
      setCreatingBase(false)
    }
  }

  const selectedSpace =
    selected?.kind === 'space' ? spaces.find((s) => s.id === selected.id) || null : null
  const selectedTreeBase = useMemo(() => {
    if (selected?.kind !== 'kb') return null
    for (const sp of tree) {
      const found = sp.bases.find((b) => b.id === selected.id)
      if (found) return found
    }
    return null
  }, [selected, tree])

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
          selectedCodeKey={
            selected?.kind === 'kb' && codeJumpTarget?.path
              ? `code-file:${selected.id}:${codeJumpTarget.path}`
              : null
          }
          onToggleKey={toggleTreeKey}
          onSelectSpace={(spaceId) => {
            expandKeys(`space:${spaceId}`)
            setSelected({ kind: 'space', id: spaceId })
            if (isSheet) setOpenMobile(false)
          }}
          onSelectBase={(kbId, spaceId) => {
            expandKeys(`space:${spaceId}`, `kb:${kbId}`)
            setCodeJumpTarget(null)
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
          onSelectCodeFile={(kbId, spaceId, filePath) => {
            expandKeys(`space:${spaceId}`, `kb:${kbId}`)
            setSelected({ kind: 'kb', id: kbId, spaceId })
            setCodeJumpTarget({ path: filePath, seq: Date.now() })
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
              const cachedDocs = qc.getQueryData<KbDocumentRecord[]>(['kb-base-docs', selected.kbId, 'all']) || []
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
        ) : selected.kind === 'kb' && selectedTreeBase?.kb_kind === 'code_repo' ? (
          <CodeBaseDetailLoader
            kbId={selected.id}
            spaces={spaces}
            models={models}
            jumpTarget={codeJumpTarget}
            onDeleted={() => {
              const delKbId = selected.id
              qc.setQueryData(['kb-tree'], (old: typeof tree | undefined) =>
                (old || []).map((s) => ({ ...s, bases: s.bases.filter((b) => b.id !== delKbId) })),
              )
              qc.removeQueries({ queryKey: ['kb-base-detail', delKbId] })
              qc.removeQueries({ queryKey: ['kb-code-overview', delKbId] })
              setSelected({ kind: 'space', id: selected.spaceId })
              refreshTree()
            }}
            onUpdated={refreshTree}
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

      {/* 新建知识库弹窗（支持文档知识库 / 代码知识库） */}
      <Dialog open={Boolean(createBaseSpaceId)} onOpenChange={(o) => !o && resetCreateBaseModal()}>
        <DialogContent className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>新建知识库</DialogTitle>
          </DialogHeader>
          <form onSubmit={handleCreateBase} className="flex flex-col gap-4">
            <div className="grid grid-cols-2 gap-1.5 rounded-lg border bg-muted/40 p-1">
              <button
                type="button"
                data-testid="kb-create-kind-document"
                onClick={() => setNewBaseKind('document')}
                className={cn(
                  'flex items-center justify-center gap-1.5 rounded-md py-1.5 text-xs font-medium transition-colors',
                  newBaseKind === 'document'
                    ? 'bg-background text-foreground shadow-xs'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                <Database className="size-3.5" /> 文档知识库
              </button>
              <button
                type="button"
                data-testid="kb-create-kind-code"
                onClick={() => setNewBaseKind('code_repo')}
                className={cn(
                  'flex items-center justify-center gap-1.5 rounded-md py-1.5 text-xs font-medium transition-colors',
                  newBaseKind === 'code_repo'
                    ? 'bg-background text-foreground shadow-xs'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                <Code2 className="size-3.5 text-emerald-600 dark:text-emerald-400" /> 代码知识库
              </button>
            </div>

            {newBaseKind === 'code_repo' && (codeProjectsQ.data?.length ?? 0) > 0 && (
              <Field>
                <FieldLabel>从已有测试项目快捷导入（可选）</FieldLabel>
                <Select
                  value={newCodeProjectId}
                  onValueChange={(pid) => {
                    setNewCodeProjectId(pid)
                    const proj = (codeProjectsQ.data || []).find((p) => p.id === pid)
                    if (proj) {
                      if (!newBaseName.trim()) setNewBaseName(`${proj.name} 代码库`)
                      if (proj.repository) setNewCodeRepoUrl(proj.repository)
                      if (proj.default_branch) setNewCodeBranch(proj.default_branch)
                      if (proj.git_credential_id) setNewCodeCredId(proj.git_credential_id)
                      setNewCodeBranches([])
                    }
                  }}
                >
                  <SelectTrigger className="w-full">
                    <SelectValue placeholder="选择已有项目自动填充仓库信息" />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value={NONE_VAL}>手动填写仓库地址</SelectItem>
                    {(codeProjectsQ.data || []).map((p) => (
                      <SelectItem key={p.id} value={p.id}>
                        {p.name}
                        {p.framework_name ? ` (${p.framework_name})` : ''}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </Field>
            )}

            <Field>
              <FieldLabel>知识库名称</FieldLabel>
              <Input
                autoFocus
                required
                value={newBaseName}
                onChange={(e) => setNewBaseName(e.target.value)}
                placeholder={newBaseKind === 'code_repo' ? '例如：桌面端主工程源码' : '例如：排障手册与 FAQ'}
              />
            </Field>
            <Field>
              <FieldLabel>描述（可选）</FieldLabel>
              <Textarea
                rows={2}
                value={newBaseDesc}
                onChange={(e) => setNewBaseDesc(e.target.value)}
                placeholder={
                  newBaseKind === 'code_repo'
                    ? '简要说明该仓库负责的业务模块与技术栈…'
                    : '说明该知识库包含的文档类型与使用场景…'
                }
              />
            </Field>

            {newBaseKind === 'code_repo' ? (
              <>
                <Field>
                  <FieldLabel>Git 仓库地址</FieldLabel>
                  <Input
                    required
                    value={newCodeRepoUrl}
                    onChange={(e) => setNewCodeRepoUrl(e.target.value)}
                    placeholder="https://git.example.com/group/repo.git"
                    className="font-mono text-xs"
                  />
                </Field>
                <FieldGroup className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <Field>
                    <FieldLabel>Git 凭据</FieldLabel>
                    <Select value={newCodeCredId} onValueChange={setNewCodeCredId}>
                      <SelectTrigger className="w-full">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={NONE_VAL}>自动匹配 / 公开仓库</SelectItem>
                        {(codeCredsQ.data || []).map((c) => (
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
                      {newCodeBranches.length > 0 ? (
                        <Select value={newCodeBranch} onValueChange={setNewCodeBranch}>
                          <SelectTrigger className="flex-1 font-mono text-xs">
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            {newCodeBranches.map((b) => (
                              <SelectItem key={b} value={b}>
                                {b}
                              </SelectItem>
                            ))}
                          </SelectContent>
                        </Select>
                      ) : (
                        <Input
                          value={newCodeBranch}
                          onChange={(e) => setNewCodeBranch(e.target.value)}
                          placeholder="main"
                          className="flex-1 font-mono text-xs"
                        />
                      )}
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        onClick={handleFetchNewCodeBranches}
                        disabled={fetchingNewBranches}
                      >
                        {fetchingNewBranches ? (
                          <LoaderCircle className="size-3.5 animate-spin" />
                        ) : (
                          '获取分支'
                        )}
                      </Button>
                    </div>
                  </Field>
                </FieldGroup>
                <FieldGroup className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <Field>
                    <FieldLabel>子目录限定（可选）</FieldLabel>
                    <Input
                      value={newCodeSubpath}
                      onChange={(e) => setNewCodeSubpath(e.target.value)}
                      placeholder="大仓可填如 packages/core"
                      className="font-mono text-xs"
                    />
                  </Field>
                  <Field>
                    <FieldLabel>排除 Glob（逗号分隔，可选）</FieldLabel>
                    <Input
                      value={newCodeExcludes}
                      onChange={(e) => setNewCodeExcludes(e.target.value)}
                      placeholder="third_party/**, generated/**"
                      className="font-mono text-xs"
                    />
                  </Field>
                </FieldGroup>
                <div className="flex items-center justify-between rounded-lg border px-3 py-2 text-xs">
                  <span>创建后立即同步代码并构建索引</span>
                  <Switch checked={newCodeSyncNow} onCheckedChange={setNewCodeSyncNow} />
                </div>
              </>
            ) : (
              <>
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
              </>
            )}

            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={resetCreateBaseModal}>
                取消
              </Button>
              <Button
                type="submit"
                disabled={
                  creatingBase ||
                  !newBaseName.trim() ||
                  (newBaseKind === 'code_repo' && !newCodeRepoUrl.trim())
                }
              >
                {creatingBase && <LoaderCircle className="size-3.5 animate-spin" />}
                {newBaseKind === 'code_repo' ? '创建代码知识库' : '创建知识库'}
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
// Code Base Detail Loader (delegates to CodeKbPanel)
// ============================================================================

function CodeBaseDetailLoader({
  kbId,
  spaces,
  models,
  jumpTarget,
  onDeleted,
  onUpdated,
}: {
  kbId: string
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
  const baseQ = useQuery({
    queryKey: ['kb-base-detail', kbId],
    queryFn: () => knowledgeApi.getBase(kbId),
  })
  if (baseQ.isPending) {
    return (
      <div className="flex flex-1 items-center justify-center gap-2 text-xs text-muted-foreground">
        <LoaderCircle className="size-4 animate-spin" /> 加载代码知识库…
      </div>
    )
  }
  if (baseQ.isError || !baseQ.data) {
    return (
      <div className="flex flex-1 items-center justify-center text-xs text-destructive">
        {(baseQ.error as Error)?.message || '加载代码知识库失败'}
      </div>
    )
  }
  return (
    <CodeKbPanel
      key={kbId}
      kbId={kbId}
      base={baseQ.data}
      spaces={spaces}
      models={models}
      jumpTarget={jumpTarget}
      onDeleted={onDeleted}
      onUpdated={onUpdated}
    />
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
  tree: Array<{
    id: string
    name: string
    bases: Array<{ id: string; name: string; space_id: string; kb_kind?: KbKind }>
  }>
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
  const foldersQ = useKbFolderSummary(kbId, true)
  const membersQ = useQuery({
    queryKey: ['kb-base-members', kbId],
    queryFn: () => knowledgeApi.listBaseMembers(kbId),
  })

  const [docFilter, setDocFilter] = useState('')
  const deferredDocFilter = useDeferredValue(docFilter)
  const trimmedDocFilter = deferredDocFilter.trim()
  const [viewMode, setViewMode] = useState<'tree' | 'list'>('tree')
  const [listLoadMode, setListLoadMode] = useState<'scroll' | 'page'>('scroll')
  const [pageSize, setPageSize] = useState<number>(KB_DOC_PAGE_SIZE)
  const [page, setPage] = useState(1)
  const [pageInput, setPageInput] = useState('1')
  const [expandedFolders, setExpandedFolders] = useState<Set<string>>(() => new Set())
  const [autoExpandedKb, setAutoExpandedKb] = useState<string | null>(null)
  const [selectedDocIds, setSelectedDocIds] = useState<Set<string>>(() => new Set())
  const selectedFolderFallbackRef = useRef<Map<string, string>>(new Map())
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
  const canEdit = base?.effective_role === 'admin'
  const activeCount = foldersQ.data?.active_count ?? 0
  const kbTotal = foldersQ.data?.kb_total ?? base?.doc_count ?? 0
  const folderTree = useMemo(() => buildFolderTreeFromSummary(foldersQ.data), [foldersQ.data])
  const hasFolders = folderTree.folderCount > 0
  const isTreeMode = hasFolders && viewMode === 'tree'

  useEffect(() => {
    setSelectedDocIds(new Set())
    selectedFolderFallbackRef.current = new Map()
    setExpandedFolders(new Set())
    setAutoExpandedKb(null)
    setPage(1)
    setPageInput('1')
  }, [kbId])

  useEffect(() => {
    setPage(1)
    setPageInput('1')
  }, [trimmedDocFilter, pageSize, listLoadMode])

  useEffect(() => {
    setPageInput(String(page))
  }, [page])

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

  // 首次进入含少量顶层目录（≤3）的知识库时默认展开顶层目录；目录较多时保持折叠避免并发请求风暴
  useEffect(() => {
    if (autoExpandedKb === kbId || !folderTree.rootFolders.length) return
    if (folderTree.rootFolders.length <= 3) {
      setExpandedFolders(new Set(folderTree.rootFolders.map((f) => `folder:${f.path}`)))
    }
    setAutoExpandedKb(kbId)
  }, [kbId, autoExpandedKb, folderTree.rootFolders])

  // ---- 平铺：滚动加载 ----
  const flatInfQ = useInfiniteQuery({
    queryKey: ['kb-base-docs', kbId, 'list-inf', trimmedDocFilter, pageSize],
    initialPageParam: 1,
    queryFn: ({ pageParam }) =>
      knowledgeApi.listDocumentsPage(kbId, {
        page: pageParam,
        pageSize,
        q: trimmedDocFilter || undefined,
      }),
    getNextPageParam: (last) => (last.has_more ? last.page + 1 : undefined),
    enabled: !isTreeMode && listLoadMode === 'scroll' && !foldersQ.isPending,
    staleTime: 15_000,
    refetchInterval: activeCount > 0 ? 3500 : false,
  })

  // ---- 平铺：分页翻页 ----
  const flatPageQ = useQuery({
    queryKey: ['kb-base-docs', kbId, 'list-page', page, pageSize, trimmedDocFilter],
    queryFn: () =>
      knowledgeApi.listDocumentsPage(kbId, {
        page,
        pageSize,
        q: trimmedDocFilter || undefined,
      }),
    enabled: !isTreeMode && listLoadMode === 'page' && !foldersQ.isPending,
    placeholderData: keepPreviousData,
    staleTime: 15_000,
    refetchInterval: activeCount > 0 ? 3500 : false,
  })

  // ---- 目录树搜索态：服务端过滤 + 滚动加载 ----
  const searchTreeInfQ = useInfiniteQuery({
    queryKey: ['kb-base-docs', kbId, 'search-tree', trimmedDocFilter, pageSize],
    initialPageParam: 1,
    queryFn: ({ pageParam }) =>
      knowledgeApi.listDocumentsPage(kbId, {
        page: pageParam,
        pageSize,
        q: trimmedDocFilter,
      }),
    getNextPageParam: (last) => (last.has_more ? last.page + 1 : undefined),
    enabled: isTreeMode && Boolean(trimmedDocFilter),
    staleTime: 15_000,
    refetchInterval: activeCount > 0 ? 3500 : false,
  })

  // ---- 目录树非搜索态：按目录懒加载 + 目录内分批滚动加载 ----
  const folderRequests = useMemo(() => {
    if (!isTreeMode || trimmedDocFilter || !foldersQ.data) return []
    const reqs: Array<{ kbId: string; folderPath: string }> = []
    if (foldersQ.data.root_count > 0) {
      reqs.push({ kbId, folderPath: '' })
    }
    const sortedExpanded = Array.from(expandedFolders)
      .filter((k) => k.startsWith('folder:'))
      .map((k) => k.slice('folder:'.length))
      .filter((p) => {
        const node = folderTree.nodeByPath.get(p)
        return Boolean(node && node.directCount > 0)
      })
      .sort()
    for (const p of sortedExpanded) {
      reqs.push({ kbId, folderPath: p })
    }
    return reqs
  }, [isTreeMode, trimmedDocFilter, foldersQ.data, expandedFolders, folderTree, kbId])

  const activePollTargets = useMemo(() => {
    if (!folderRequests.length || !foldersQ.data) return []
    const activeSet = new Set(getActiveFolderPaths(foldersQ.data))
    if (!activeSet.size) return []
    return folderRequests.filter((r) => activeSet.has(r.folderPath))
  }, [folderRequests, foldersQ.data])

  const folderLoader = useFolderDocsMap(folderRequests, pageSize, activePollTargets)

  const flatDocs = useMemo(() => {
    if (isTreeMode) return []
    if (listLoadMode === 'page') return flatPageQ.data?.items ?? []
    const pages = flatInfQ.data?.pages
    if (!pages?.length) return []
    const seen = new Set<string>()
    const out: KbDocumentRecord[] = []
    for (const pg of pages) {
      for (const item of pg.items) {
        if (!seen.has(item.id)) {
          seen.add(item.id)
          out.push(item)
        }
      }
    }
    return out
  }, [isTreeMode, listLoadMode, flatPageQ.data, flatInfQ.data])

  const flatTotal =
    listLoadMode === 'page'
      ? (flatPageQ.data?.total ?? 0)
      : (flatInfQ.data?.pages[flatInfQ.data.pages.length - 1]?.total ?? kbTotal)
  const totalPages = Math.max(1, Math.ceil(flatTotal / pageSize))
  const safePage = Math.min(page, totalPages)

  const searchMatchedDocs = useMemo(() => {
    const pages = searchTreeInfQ.data?.pages
    if (!pages?.length) return []
    const seen = new Set<string>()
    const out: KbDocumentRecord[] = []
    for (const pg of pages) {
      for (const item of pg.items) {
        if (!seen.has(item.id)) {
          seen.add(item.id)
          out.push(item)
        }
      }
    }
    return out
  }, [searchTreeInfQ.data])
  const searchTotal =
    searchTreeInfQ.data?.pages[searchTreeInfQ.data.pages.length - 1]?.total ?? 0

  const visibleTreeRows = useMemo<DocTableTreeRow[]>(() => {
    if (!isTreeMode) return []
    if (trimmedDocFilter) {
      const matchedTree = buildScopeFileTree(searchMatchedDocs)
      return flattenScopeFiles(matchedTree, new Set(), true).map((row) =>
        row.kind === 'folder'
          ? {
              kind: 'folder',
              key: row.key,
              depth: row.depth,
              folder: { path: row.folder.path, name: row.folder.name, fileCount: row.folder.fileCount },
            }
          : { kind: 'doc', key: row.key, depth: row.depth, doc: row.doc },
      )
    }

    const out: DocTableTreeRow[] = []
    const walkFolderDocs = (folderPath: string, depth: number) => {
      const st = folderLoader.getState(kbId, folderPath)
      if (!st || (st.loading && !st.loaded)) {
        out.push({
          kind: 'message',
          key: `msg:${folderPath}:loading`,
          depth,
          folderPath,
          text: '加载文件…',
          loading: true,
        })
        return
      }
      if (st.error && !st.loaded) {
        out.push({
          kind: 'message',
          key: `msg:${folderPath}:error`,
          depth,
          folderPath,
          text: `加载失败：${st.error}`,
          error: true,
        })
        return
      }
      for (let i = 0; i < st.items.length; i += 1) {
        const doc = st.items[i]
        out.push({ kind: 'doc', key: `doc:${doc.id}`, depth, doc })
      }
      if (st.hasMore) {
        out.push({
          kind: 'load-more',
          key: `more:${folderPath}`,
          depth,
          folderPath,
          loaded: st.items.length,
          total: st.total,
          loading: st.loadingMore,
          error: st.error,
        })
      }
    }

    const walk = (nodes: LazyFolderTreeNode[], depth: number) => {
      for (const node of nodes) {
        const key = `folder:${node.path}`
        out.push({
          kind: 'folder',
          key,
          depth,
          folder: {
            path: node.path,
            name: node.name,
            fileCount: node.fileCount,
            directCount: node.directCount,
          },
        })
        if (expandedFolders.has(key)) {
          if (node.children.length) walk(node.children, depth + 1)
          if (node.directCount > 0) walkFolderDocs(node.path, depth + 1)
        }
      }
    }

    walk(folderTree.rootFolders, 0)
    if ((foldersQ.data?.root_count ?? 0) > 0) {
      walkFolderDocs('', 0)
    }
    return out
  }, [isTreeMode, trimmedDocFilter, searchMatchedDocs, folderTree, expandedFolders, folderLoader, kbId, foldersQ.data])

  const docFolderById = useMemo(() => {
    const map = new Map<string, string>()
    const add = (doc: KbDocumentRecord) => {
      const normalized = (doc.relative_path || doc.file_name).replaceAll('\\', '/')
      const idx = normalized.lastIndexOf('/')
      map.set(doc.id, idx >= 0 ? normalized.slice(0, idx) : '')
    }
    if (isTreeMode) {
      for (const r of visibleTreeRows) {
        if (r.kind === 'doc') add(r.doc)
      }
    } else {
      for (const d of flatDocs) add(d)
    }
    return map
  }, [isTreeMode, visibleTreeRows, flatDocs])

  const selectedCountByFolder = useMemo(() => {
    if (!isTreeMode || selectedDocIds.size === 0) return new Map<string, number>()
    const counts = new Map<string, number>()
    for (const id of selectedDocIds) {
      const fp = docFolderById.get(id) ?? selectedFolderFallbackRef.current.get(id)
      if (!fp) continue
      const parts = fp.split('/').filter(Boolean)
      let prefix = ''
      for (let d = 0; d < parts.length; d += 1) {
        prefix = d === 0 ? parts[d] : `${prefix}/${parts[d]}`
        counts.set(prefix, (counts.get(prefix) ?? 0) + 1)
      }
    }
    return counts
  }, [isTreeMode, selectedDocIds, docFolderById])

  const toggleFolderKey = useCallback((key: string) => {
    setExpandedFolders((prev) => {
      const next = new Set(prev)
      if (next.has(key)) next.delete(key)
      else next.add(key)
      return next
    })
  }, [])
  const toggleDocSelect = useCallback((id: string, checked: boolean) => {
    setSelectedDocIds((prev) => {
      if (checked === prev.has(id)) return prev
      const next = new Set(prev)
      if (checked) next.add(id)
      else {
        next.delete(id)
        selectedFolderFallbackRef.current.delete(id)
      }
      return next
    })
  }, [])
  const toggleFolderSelect = useCallback(
    (folder: TableFolderMeta, checked: boolean) => {
      void (async () => {
        try {
          const res = await knowledgeApi.listDocumentIds(kbId, {
            folder: folder.path,
            recursive: true,
            q: trimmedDocFilter || undefined,
          })
          if (res.truncated) {
            toast.warning(`目录文件超过 20,000 篇，本次仅勾选前 ${res.ids.length} 篇`)
          }
          setSelectedDocIds((prev) => {
            const next = new Set(prev)
            if (checked) {
              for (const id of res.ids) {
                next.add(id)
                if (!selectedFolderFallbackRef.current.has(id)) {
                  selectedFolderFallbackRef.current.set(id, folder.path)
                }
              }
            } else {
              for (const id of res.ids) {
                next.delete(id)
                selectedFolderFallbackRef.current.delete(id)
              }
            }
            return next
          })
        } catch (err) {
          toast.error((err as Error).message || '读取目录文档列表失败')
        }
      })()
    },
    [kbId, trimmedDocFilter],
  )
  const toggleAllVisible = useCallback(
    (checked: boolean) => {
      const ids = isTreeMode
        ? visibleTreeRows.filter((r): r is Extract<DocTableTreeRow, { kind: 'doc' }> => r.kind === 'doc').map((r) => r.doc.id)
        : flatDocs.map((d) => d.id)
      if (!checked) {
        setSelectedDocIds((prev) => {
          const next = new Set(prev)
          for (const id of ids) {
            next.delete(id)
            selectedFolderFallbackRef.current.delete(id)
          }
          return next
        })
      } else {
        setSelectedDocIds((prev) => {
          const next = new Set(prev)
          for (const id of ids) next.add(id)
          return next
        })
      }
    },
    [isTreeMode, visibleTreeRows, flatDocs],
  )
  const handleLoadMoreFolder = useCallback(
    (folderPath: string) => {
      folderLoader.loadMore(kbId, folderPath)
    },
    [folderLoader, kbId],
  )
  const handleRetryFolder = useCallback(
    (folderPath: string) => {
      folderLoader.retry(kbId, folderPath)
    },
    [folderLoader, kbId],
  )
  const handleLoadMoreFlat = useCallback(() => {
    if (isTreeMode) {
      if (trimmedDocFilter && searchTreeInfQ.hasNextPage && !searchTreeInfQ.isFetchingNextPage) {
        void searchTreeInfQ.fetchNextPage()
      }
      return
    }
    if (listLoadMode === 'scroll' && flatInfQ.hasNextPage && !flatInfQ.isFetchingNextPage) {
      void flatInfQ.fetchNextPage()
    }
  }, [isTreeMode, trimmedDocFilter, searchTreeInfQ, listLoadMode, flatInfQ])
  const handleStopSingleDoc = useCallback(
    (docId: string) => {
      void (async () => {
        await knowledgeApi.stopDocuments([docId])
        toast.info('已停止解析')
        void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
      })()
    },
    [qc, kbId],
  )
  const handleReparseSingleDoc = useCallback(
    (docId: string) => {
      void (async () => {
        await knowledgeApi.reparseDocument(docId)
        toast.success('已重新排队解析')
        void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
      })()
    },
    [qc, kbId],
  )
  const handleDeleteSingleDoc = useCallback(
    (docId: string) => {
      void (async () => {
        await knowledgeApi.deleteDocument(docId)
        toast.success('文档已删除')
        setSelectedDocIds((prev) => {
          if (!prev.has(docId)) return prev
          const next = new Set(prev)
          next.delete(docId)
          return next
        })
        void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
        onUpdated()
      })()
    },
    [qc, kbId, onUpdated],
  )

  const allOtherBases = useMemo(
    () =>
      tree.flatMap((sp) =>
        sp.bases
          .filter((b) => b.id !== kbId && b.kb_kind !== 'code_repo')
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
      if (rebuildAfter && kbTotal > 0) {
        const res = await knowledgeApi.rebuildBase(kbId)
        toast.success(`知识库配置已保存，${res.message}`)
        void qc.invalidateQueries({ queryKey: ['kb-base-docs', kbId] })
      } else {
        toast.success(
          chunkingChanged && kbTotal > 0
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
    await saveBaseConfig(chunkingChanged && kbTotal > 0)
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
            <FileText className="size-3.5" /> 文档管理 ({kbTotal})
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
              {canEdit && selectedDocIds.size > 0 && (
                <>
                  <Badge variant="secondary" className="text-xs">
                    已选 {selectedDocIds.size} 篇
                  </Badge>
                  <Button
                    size="xs"
                    variant="outline"
                    onClick={async () => {
                      const res = await knowledgeApi.stopDocuments(Array.from(selectedDocIds))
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
                      const ids = Array.from(selectedDocIds)
                      for (const id of ids) {
                        await knowledgeApi.deleteDocument(id)
                      }
                      toast.success(`已删除 ${ids.length} 篇文档`)
                      setSelectedDocIds(new Set())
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
                    data-testid="kb-view-mode-tree"
                    className={cn(
                      'inline-flex items-center gap-1 rounded px-2 py-0.5 transition-colors',
                      viewMode === 'tree'
                        ? 'bg-primary text-primary-foreground'
                        : 'text-muted-foreground hover:text-foreground',
                    )}
                    onClick={() => startTransition(() => setViewMode('tree'))}
                  >
                    <FolderTree className="size-3" /> 目录树
                  </button>
                  <button
                    type="button"
                    data-testid="kb-view-mode-list"
                    className={cn(
                      'inline-flex items-center gap-1 rounded px-2 py-0.5 transition-colors',
                      viewMode === 'list'
                        ? 'bg-primary text-primary-foreground'
                        : 'text-muted-foreground hover:text-foreground',
                    )}
                    onClick={() => startTransition(() => setViewMode('list'))}
                  >
                    <List className="size-3" /> 平铺
                  </button>
                </div>
              )}
              {hasFolders && viewMode === 'tree' && !trimmedDocFilter && (
                <Button
                  size="xs"
                  variant="ghost"
                  onClick={() => {
                    startTransition(() => {
                      const allPaths = Array.from(folderTree.nodeByPath.keys()).map((p) => `folder:${p}`)
                      if (expandedFolders.size > 0 && expandedFolders.size >= Math.min(allPaths.length, 40)) {
                        setExpandedFolders(new Set())
                        return
                      }
                      if (allPaths.length > 40) {
                        setExpandedFolders(new Set(folderTree.rootFolders.map((f) => `folder:${f.path}`)))
                        toast.info(`目录较多（${allPaths.length} 个），已优先展开顶层目录`)
                      } else {
                        setExpandedFolders(new Set(allPaths))
                      }
                    })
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

          <VirtualizedDocumentTable
            resetKey={
              isTreeMode
                ? `${kbId}:tree:${trimmedDocFilter}`
                : listLoadMode === 'page'
                  ? `${kbId}:list:page:${safePage}:${pageSize}:${trimmedDocFilter}`
                  : `${kbId}:list:scroll:${trimmedDocFilter}:${pageSize}`
            }
            canEdit={canEdit}
            isPending={
              foldersQ.isPending ||
              (isTreeMode
                ? Boolean(trimmedDocFilter) && searchTreeInfQ.isPending
                : listLoadMode === 'page'
                  ? flatPageQ.isPending
                  : flatInfQ.isPending)
            }
            isTreeMode={isTreeMode}
            hasFilter={Boolean(trimmedDocFilter)}
            emptyText={trimmedDocFilter ? '没有匹配的目录或文件' : undefined}
            flatDocs={flatDocs}
            visibleTreeRows={visibleTreeRows}
            expandedFolders={expandedFolders}
            selectedDocIds={selectedDocIds}
            selectedCountByFolder={selectedCountByFolder}
            hasMoreList={
              isTreeMode
                ? Boolean(trimmedDocFilter && searchTreeInfQ.hasNextPage)
                : listLoadMode === 'scroll' && Boolean(flatInfQ.hasNextPage)
            }
            loadingMoreList={
              isTreeMode
                ? Boolean(trimmedDocFilter && searchTreeInfQ.isFetchingNextPage)
                : listLoadMode === 'scroll' && Boolean(flatInfQ.isFetchingNextPage)
            }
            loadMoreListError={
              isTreeMode
                ? searchTreeInfQ.isFetchNextPageError
                  ? ((searchTreeInfQ.error as Error)?.message || '加载失败')
                  : undefined
                : listLoadMode === 'scroll' && flatInfQ.isFetchNextPageError
                  ? ((flatInfQ.error as Error)?.message || '加载失败')
                  : undefined
            }
            totalListCount={isTreeMode ? searchTotal : flatTotal}
            statusBadge={statusBadge}
            onToggleAllVisible={toggleAllVisible}
            onToggleFolderOpen={toggleFolderKey}
            onToggleFolderSelect={toggleFolderSelect}
            onToggleDocSelect={toggleDocSelect}
            onLoadMoreList={handleLoadMoreFlat}
            onLoadMoreFolder={handleLoadMoreFolder}
            onRetryFolder={handleRetryFolder}
            onOpenDoc={onOpenDoc}
            onStopDoc={handleStopSingleDoc}
            onReparseDoc={handleReparseSingleDoc}
            onDeleteDoc={handleDeleteSingleDoc}
          />

          {/* 底部状态与分页/滚动加载控制栏 */}
          <div
            data-testid="kb-doc-pagination-bar"
            className="flex flex-wrap items-center justify-between gap-2 rounded-lg border bg-muted/20 px-3 py-1.5 text-xs text-muted-foreground"
          >
            <div className="flex flex-wrap items-center gap-2 tabular-nums">
              {isTreeMode ? (
                trimmedDocFilter ? (
                  <span>
                    匹配 {searchTotal} 篇 · 已加载 {searchMatchedDocs.length} 篇
                  </span>
                ) : (
                  <span>
                    共 {kbTotal} 篇 · {folderTree.folderCount} 个目录（展开按目录懒加载，每批 {pageSize} 篇）
                  </span>
                )
              ) : listLoadMode === 'scroll' ? (
                <span>
                  已加载 {flatDocs.length} / {flatTotal} 篇
                  {!flatInfQ.hasNextPage && flatTotal > 0 ? ' · 已全部加载' : ''}
                </span>
              ) : (
                <span>
                  共 {flatTotal} 篇 · 第 {safePage} / {totalPages} 页
                </span>
              )}
              {activeCount > 0 && (
                <Badge variant="secondary" className="gap-1 font-normal text-[11px]">
                  <LoaderCircle className="size-3 animate-spin" /> {activeCount} 篇解析中
                </Badge>
              )}
            </div>

            <div className="flex flex-wrap items-center gap-2">
              {!isTreeMode && (
                <div className="flex items-center rounded-md border bg-background p-0.5 text-[11px]">
                  <button
                    type="button"
                    data-testid="kb-list-mode-scroll"
                    className={cn(
                      'rounded px-2 py-0.5 transition-colors',
                      listLoadMode === 'scroll'
                        ? 'bg-primary text-primary-foreground'
                        : 'text-muted-foreground hover:text-foreground',
                    )}
                    onClick={() => startTransition(() => setListLoadMode('scroll'))}
                  >
                    滚动加载
                  </button>
                  <button
                    type="button"
                    data-testid="kb-list-mode-page"
                    className={cn(
                      'rounded px-2 py-0.5 transition-colors',
                      listLoadMode === 'page'
                        ? 'bg-primary text-primary-foreground'
                        : 'text-muted-foreground hover:text-foreground',
                    )}
                    onClick={() => startTransition(() => setListLoadMode('page'))}
                  >
                    分页
                  </button>
                </div>
              )}

              <select
                data-testid="kb-page-size-select"
                aria-label="每页或每批加载数量"
                value={pageSize}
                onChange={(e) => setPageSize(Number(e.target.value))}
                className="h-7 rounded-md border bg-background px-2 text-xs text-foreground outline-none focus:ring-1 focus:ring-ring"
              >
                {KB_DOC_PAGE_SIZES.map((sz) => (
                  <option key={sz} value={sz}>
                    {sz} 条/{isTreeMode || listLoadMode === 'scroll' ? '批' : '页'}
                  </option>
                ))}
              </select>

              {!isTreeMode && listLoadMode === 'scroll' && flatInfQ.hasNextPage && (
                <Button
                  size="xs"
                  variant="outline"
                  data-testid="kb-load-more-btn"
                  disabled={flatInfQ.isFetchingNextPage}
                  onClick={handleLoadMoreFlat}
                >
                  {flatInfQ.isFetchingNextPage && <LoaderCircle className="size-3 animate-spin" />}
                  加载更多
                </Button>
              )}

              {!isTreeMode && listLoadMode === 'page' && (
                <div className="flex items-center gap-1">
                  <Button
                    size="icon-xs"
                    variant="outline"
                    aria-label="首页"
                    disabled={safePage <= 1 || flatPageQ.isFetching}
                    onClick={() => setPage(1)}
                  >
                    <ChevronsLeft className="size-3.5" />
                  </Button>
                  <Button
                    size="icon-xs"
                    variant="outline"
                    data-testid="kb-page-prev"
                    aria-label="上一页"
                    disabled={safePage <= 1 || flatPageQ.isFetching}
                    onClick={() => setPage((p) => Math.max(1, p - 1))}
                  >
                    <ChevronLeft className="size-3.5" />
                  </Button>
                  <Input
                    data-testid="kb-page-input"
                    aria-label="跳转页码"
                    value={pageInput}
                    onChange={(e) => setPageInput(e.target.value.replace(/[^\d]/g, ''))}
                    onBlur={() => {
                      const n = Number(pageInput)
                      if (Number.isFinite(n) && n >= 1) setPage(Math.min(totalPages, Math.floor(n)))
                      else setPageInput(String(safePage))
                    }}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        const n = Number(pageInput)
                        if (Number.isFinite(n) && n >= 1) setPage(Math.min(totalPages, Math.floor(n)))
                        else setPageInput(String(safePage))
                      }
                    }}
                    className="h-7 w-12 px-1.5 text-center font-mono text-xs tabular-nums"
                  />
                  <span className="px-0.5 font-mono text-[11px] tabular-nums">/ {totalPages}</span>
                  <Button
                    size="icon-xs"
                    variant="outline"
                    data-testid="kb-page-next"
                    aria-label="下一页"
                    disabled={safePage >= totalPages || flatPageQ.isFetching}
                    onClick={() => setPage((p) => Math.min(totalPages, p + 1))}
                  >
                    <ChevronRight className="size-3.5" />
                  </Button>
                  <Button
                    size="icon-xs"
                    variant="outline"
                    aria-label="末页"
                    disabled={safePage >= totalPages || flatPageQ.isFetching}
                    onClick={() => setPage(totalPages)}
                  >
                    <ChevronsRight className="size-3.5" />
                  </Button>
                </div>
              )}
            </div>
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

                {chunkingChanged && kbTotal > 0 && (
                  <p className="rounded-lg border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-900 dark:text-amber-200">
                    分块策略或切分参数已修改，库内已有 {kbTotal} 篇文档需要重建索引才会按新策略重新切分。
                  </p>
                )}

                {canEdit && (
                  <div className="flex justify-end gap-2">
                    {chunkingChanged && kbTotal > 0 && (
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
                      {chunkingChanged && kbTotal > 0 ? '保存并重建索引' : '保存配置'}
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
            <DialogTitle>移动 {selectedDocIds.size} 篇文档至其他知识库</DialogTitle>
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
                    const res = await knowledgeApi.moveDocuments(Array.from(selectedDocIds), moveTargetKbId)
                    toast.success(
                      res.reindexing
                        ? `已移动 ${res.moved} 篇文档，后台正在按目标库嵌入模型重建向量`
                        : `已移动 ${res.moved} 篇文档`,
                    )
                    setMoveDocsOpen(false)
                    setSelectedDocIds(new Set())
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
  tree: Array<{
    id: string
    name: string
    bases: Array<{ id: string; name: string; kb_kind?: KbKind }>
  }>
  onOpenViewer: (t: DocumentViewerTarget) => void
}) {
  const [query, setQuery] = useState('')
  const [mode, setMode] = useState<'hybrid' | 'semantic' | 'keyword'>('hybrid')
  const [kbId, setKbId] = useState<string>('__all__')
  const [topK, setTopK] = useState(8)
  const [useRerank, setUseRerank] = useState(true)
  const [searching, setSearching] = useState(false)
  const [result, setResult] = useState<KbSearchResponse | null>(null)

  const allBases = tree.flatMap((sp) =>
    sp.bases
      .filter((b) => b.kb_kind !== 'code_repo')
      .map((b) => ({ id: b.id, label: `${sp.name} / ${b.name}` })),
  )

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
