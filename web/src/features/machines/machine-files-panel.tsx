import { useEffect, useRef, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import {
  ArrowUp,
  Download,
  Eye,
  Folder,
  FolderPlus,
  HardDrive,
  LoaderCircle,
  Pencil,
  RefreshCw,
  Shield,
  Trash2,
  Upload,
  X,
} from 'lucide-react'
import { toast } from 'sonner'
import { api, formatBytes } from '@/lib/api'
import { useAuth } from '@/app/auth'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Progress } from '@/components/ui/progress'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { FileViewerDialog } from '@/features/ai/components/file-viewer-pane'
import { makeRemoteFileTarget, type FileViewerTarget } from '@/features/ai/file-viewer-utils'
import { FileIcon } from '@/features/knowledge/file-icon'
import {
  formatUploadEta,
  formatUploadSpeed,
  isUploadAbortError,
  type MachineUploadProgress,
} from './machine-file-upload'

export function MachineFilesPanel({
  machineCode,
  compact = false,
  onPreviewFile,
}: {
  machineCode: string
  compact?: boolean
  onPreviewFile?: (path: string, name: string, size?: number) => void
}) {
  const { can } = useAuth()
  const canWrite =
    can('post/api/v1/machines/{machine_code}/files/upload') ||
    can('post/api/v1/machines/{machine_code}/files/mkdir') ||
    can('delete/api/v1/machines/{machine_code}/files')
  const canDownload = can('get/api/v1/machines/{machine_code}/files/download')
  const canPreview =
    can('get/api/v1/machines/{machine_code}/files/read') || canDownload

  const [filePath, setFilePath] = useState('')
  const [pathInput, setPathInput] = useState('')
  const [newDirName, setNewDirName] = useState('')
  const [renaming, setRenaming] = useState<{ path: string; name: string } | null>(null)
  const [renameTo, setRenameTo] = useState('')
  const [localPreview, setLocalPreview] = useState<FileViewerTarget | null>(null)
  const [dragOver, setDragOver] = useState(false)
  const [uploadTask, setUploadTask] = useState<{
    fileName: string
    fileSize: number
    index: number
    totalCount: number
    progress: MachineUploadProgress
  } | null>(null)
  const uploadInputRef = useRef<HTMLInputElement | null>(null)
  const uploadAbortRef = useRef<AbortController | null>(null)

  useEffect(() => {
    return () => {
      uploadAbortRef.current?.abort()
    }
  }, [])

  const startUploadFiles = async (rawFiles: FileList | File[]) => {
    const files = Array.from(rawFiles)
    if (!files.length) return
    if (uploadAbortRef.current) {
      toast.warning('当前已有文件正在上传，请等待完成或先取消')
      return
    }
    const dir = fileList?.path && fileList.path !== '__computer__' ? fileList.path : ''
    const ctrl = new AbortController()
    uploadAbortRef.current = ctrl
    let uploadedCount = 0
    try {
      for (let i = 0; i < files.length; i += 1) {
        const file = files[i]
        if (ctrl.signal.aborted) break
        setUploadTask({
          fileName: file.name,
          fileSize: file.size,
          index: i + 1,
          totalCount: files.length,
          progress: {
            loaded: 0,
            total: file.size,
            percent: 0,
            speedBytesPerSec: 0,
            etaSeconds: null,
            phase: 'uploading',
          },
        })
        await api.uploadMachineFile(machineCode, dir, file, {
          signal: ctrl.signal,
          onProgress: (progress) => {
            setUploadTask((prev) =>
              prev && prev.fileName === file.name && prev.index === i + 1
                ? { ...prev, progress }
                : prev,
            )
          },
        })
        uploadedCount += 1
        toast.success(`已上传 ${file.name}（${formatBytes(file.size)}）`)
        void refetch()
      }
    } catch (err) {
      if (isUploadAbortError(err)) {
        toast.info(
          uploadedCount > 0
            ? `已取消剩余上传（已完成 ${uploadedCount} / ${files.length} 个文件）`
            : '已取消上传',
        )
      } else {
        toast.error(err instanceof Error ? err.message : '上传失败')
      }
    } finally {
      if (uploadAbortRef.current === ctrl) {
        uploadAbortRef.current = null
      }
      setUploadTask(null)
    }
  }

  const handleOpenPreview = (path: string, name: string, size?: number) => {
    if (onPreviewFile) {
      onPreviewFile(path, name, size)
      return
    }
    setLocalPreview(
      makeRemoteFileTarget({
        machineCode,
        path,
        filename: name,
        sizeBytes: size,
      }),
    )
  }

  const { data: roots } = useQuery({
    queryKey: ['machine-file-roots', machineCode],
    queryFn: () => api.listMachineFileRoots(machineCode),
    retry: false,
  })

  const { data: fileList, isFetching, refetch } = useQuery({
    queryKey: ['machine-files', machineCode, filePath],
    queryFn: () => api.listMachineFiles(machineCode, filePath || undefined),
  })

  const navigateTo = (target: string) => {
    setFilePath(target)
    setPathInput(target === '__computer__' ? '' : target)
  }

  return (
    <div className="flex h-full flex-col gap-2.5 overflow-hidden">
      {/* 盘符与快捷目录条 */}
      {roots && (
        <div className="flex flex-wrap items-center gap-1">
          <Button size="sm" variant="outline" className="h-7 px-2 text-xs" onClick={() => navigateTo('__computer__')}>
            <HardDrive className="mr-1 size-3" /> 此电脑
          </Button>
          {(roots.shortcuts || []).map((sc) => (
            <Button
              key={sc.path}
              size="sm"
              variant={fileList?.path === sc.path ? 'secondary' : 'ghost'}
              className="h-7 px-2 text-xs"
              onClick={() => navigateTo(sc.path)}
            >
              {sc.name}
            </Button>
          ))}
          {(roots.roots || []).map((r) => (
            <Button
              key={r.path}
              size="sm"
              variant={fileList?.path === r.path ? 'secondary' : 'outline'}
              className="h-7 px-2 font-mono text-[11px]"
              onClick={() => navigateTo(r.path)}
              title={
                r.available_bytes && r.total_bytes
                  ? `可用 ${formatBytes(r.available_bytes)} / 总 ${formatBytes(r.total_bytes)}`
                  : r.path
              }
            >
              {r.name}
              {r.available_bytes ? ` (${formatBytes(r.available_bytes)})` : ''}
            </Button>
          ))}
        </div>
      )}

      {/* 路径栏与操作按钮 */}
      <div className="flex flex-wrap items-center gap-1.5">
        {fileList?.parent && (
          <Button
            size="icon"
            variant="outline"
            className="size-8"
            title="返回上级"
            onClick={() => navigateTo(fileList.parent || '')}
          >
            <ArrowUp className="size-3.5" />
          </Button>
        )}
        <Input
          value={pathInput}
          onChange={(e) => setPathInput(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') navigateTo(pathInput.trim())
          }}
          placeholder={fileList?.path || '输入远端路径回车跳转'}
          className="h-8 min-w-[140px] flex-1 font-mono text-xs"
        />
        <Button size="icon" variant="outline" className="size-8" title="刷新目录" onClick={() => refetch()}>
          <RefreshCw className={`size-3.5 ${isFetching ? 'animate-spin' : ''}`} />
        </Button>

        {canWrite && (
          <>
            {!compact && (
              <Input
                value={newDirName}
                onChange={(e) => setNewDirName(e.target.value)}
                placeholder="新建目录名"
                className="h-8 w-28 text-xs"
              />
            )}
            <Button
              size="sm"
              variant="outline"
              className="h-8 px-2.5 text-xs"
              onClick={async () => {
                const name = compact ? window.prompt('输入新建目录名')?.trim() || '' : newDirName.trim()
                if (!name) return
                const base = fileList?.path && fileList.path !== '__computer__' ? fileList.path : ''
                const target = base ? `${base}/${name}` : name
                try {
                  await api.mkdirMachineFile(machineCode, target)
                  setNewDirName('')
                  toast.success('目录已创建')
                  void refetch()
                } catch (e) {
                  toast.error(e instanceof Error ? e.message : '创建失败')
                }
              }}
            >
              <FolderPlus className="mr-1 size-3.5" /> 新建
            </Button>
            <input
              ref={uploadInputRef}
              type="file"
              multiple
              className="hidden"
              onChange={(e) => {
                const selected = e.target.files ? Array.from(e.target.files) : []
                e.target.value = ''
                if (selected.length > 0) {
                  void startUploadFiles(selected)
                }
              }}
            />
            <Button
              size="sm"
              className="h-8 px-2.5 text-xs"
              disabled={Boolean(uploadTask)}
              onClick={() => uploadInputRef.current?.click()}
            >
              {uploadTask ? (
                <>
                  <LoaderCircle className="mr-1 size-3.5 animate-spin" />
                  {uploadTask.progress.phase === 'finalizing'
                    ? '落盘中'
                    : `${Math.round(uploadTask.progress.percent)}%`}
                </>
              ) : (
                <>
                  <Upload className="mr-1 size-3.5" /> 上传
                </>
              )}
            </Button>
          </>
        )}
      </div>

      {/* 上传进度条（支持实时速率、剩余时间、落盘状态与一键取消） */}
      {uploadTask && (
        <div
          data-testid="machine-file-upload-progress"
          className="flex flex-col gap-1.5 rounded-lg border border-border/80 bg-muted/40 px-3 py-2 text-xs"
        >
          <div className="flex items-center justify-between gap-2">
            <div className="flex min-w-0 items-center gap-1.5">
              <LoaderCircle className="size-3.5 shrink-0 animate-spin text-primary" />
              <span className="truncate font-mono font-medium" title={uploadTask.fileName}>
                {uploadTask.fileName}
              </span>
              {uploadTask.totalCount > 1 && (
                <span className="shrink-0 rounded bg-secondary px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground tabular-nums">
                  {uploadTask.index}/{uploadTask.totalCount}
                </span>
              )}
            </div>
            <div className="flex shrink-0 items-center gap-2">
              <span className="font-mono font-semibold tabular-nums">
                {uploadTask.progress.phase === 'finalizing'
                  ? '100%'
                  : `${uploadTask.progress.percent.toFixed(1)}%`}
              </span>
              <Button
                type="button"
                size="icon"
                variant="ghost"
                className="size-6 text-muted-foreground hover:text-destructive"
                title="取消上传"
                aria-label="取消上传"
                onClick={() => uploadAbortRef.current?.abort()}
              >
                <X className="size-3.5" />
              </Button>
            </div>
          </div>
          <Progress value={uploadTask.progress.percent} className="h-1.5" />
          <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted-foreground tabular-nums">
            <span>
              {formatBytes(uploadTask.progress.loaded)} / {formatBytes(uploadTask.fileSize)}
            </span>
            <span>
              {uploadTask.progress.phase === 'finalizing'
                ? '正在远端刷盘并落位...'
                : [
                    formatUploadSpeed(uploadTask.progress.speedBytesPerSec),
                    formatUploadEta(uploadTask.progress.etaSeconds),
                  ]
                    .filter(Boolean)
                    .join(' · ')}
            </span>
          </div>
        </div>
      )}

      {/* 目录列表（支持拖拽上传） */}
      <div
        className={`flex-1 overflow-auto rounded-lg border transition-colors ${
          dragOver && canWrite ? 'border-primary bg-primary/5 ring-1 ring-primary/40' : ''
        }`}
        onDragOver={(e) => {
          if (!canWrite || uploadTask) return
          if (e.dataTransfer.types.includes('Files')) {
            e.preventDefault()
            setDragOver(true)
          }
        }}
        onDragLeave={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
            setDragOver(false)
          }
        }}
        onDrop={(e) => {
          if (!canWrite) return
          e.preventDefault()
          setDragOver(false)
          if (e.dataTransfer.files?.length) {
            void startUploadFiles(e.dataTransfer.files)
          }
        }}
      >
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>名称</TableHead>
              <TableHead className="w-20">大小</TableHead>
              <TableHead className="w-28 text-right">操作</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {(fileList?.entries || []).map((entry) => (
              <TableRow key={entry.path}>
                <TableCell className="max-w-[260px] truncate py-1.5">
                  {entry.is_dir ? (
                    <button
                      type="button"
                      className="inline-flex items-center gap-1.5 text-xs font-medium hover:underline"
                      onClick={() => navigateTo(entry.path)}
                    >
                      <Folder className="size-3.5 shrink-0 text-amber-500" />
                      <span className="truncate">{entry.name}</span>
                    </button>
                  ) : canPreview ? (
                    <button
                      type="button"
                      title={`点击预览 ${entry.name}`}
                      onClick={() => handleOpenPreview(entry.path, entry.name, entry.size)}
                      className="inline-flex max-w-full cursor-pointer items-center gap-1.5 font-mono text-xs text-foreground hover:text-primary hover:underline"
                    >
                      <FileIcon fileName={entry.name} className="size-3.5 shrink-0" />
                      <span className="truncate">{entry.name}</span>
                    </button>
                  ) : (
                    <span className="inline-flex max-w-full items-center gap-1.5 font-mono text-xs">
                      <FileIcon fileName={entry.name} className="size-3.5 shrink-0" />
                      <span className="truncate">{entry.name}</span>
                    </span>
                  )}
                  {entry.protected && (
                    <Shield className="ml-1.5 inline size-3 text-muted-foreground" aria-label="受保护路径" />
                  )}
                </TableCell>
                <TableCell className="py-1.5 text-xs tabular-nums text-muted-foreground">
                  {entry.is_dir ? '-' : formatBytes(entry.size)}
                </TableCell>
                <TableCell className="py-1.5 text-right">
                  <div className="flex items-center justify-end gap-0.5">
                    {!entry.is_dir && canPreview && (
                      <Button
                        size="icon"
                        variant="ghost"
                        className="size-7"
                        title="预览"
                        aria-label={`预览 ${entry.name}`}
                        onClick={() => handleOpenPreview(entry.path, entry.name, entry.size)}
                      >
                        <Eye className="size-3.5" />
                      </Button>
                    )}
                    {!entry.is_dir && canDownload && (
                      <Button size="icon" variant="ghost" className="size-7" asChild title="下载">
                        <a href={api.machineFileDownloadUrl(machineCode, entry.path)}>
                          <Download className="size-3.5" />
                        </a>
                      </Button>
                    )}
                    {canWrite && !entry.protected && fileList?.path !== '__computer__' && (
                      <>
                        <Button
                          size="icon"
                          variant="ghost"
                          className="size-7"
                          title="重命名"
                          onClick={() => {
                            setRenaming({ path: entry.path, name: entry.name })
                            setRenameTo(entry.name)
                          }}
                        >
                          <Pencil className="size-3.5" />
                        </Button>
                        <Button
                          size="icon"
                          variant="ghost"
                          className="size-7 text-destructive hover:text-destructive"
                          title="删除"
                          onClick={async () => {
                            if (!window.confirm(`确认删除 ${entry.name}？`)) return
                            try {
                              await api.deleteMachineFile(machineCode, entry.path)
                              toast.success(`已删除 ${entry.name}`)
                              void refetch()
                            } catch (e) {
                              toast.error(e instanceof Error ? e.message : '删除失败')
                            }
                          }}
                        >
                          <Trash2 className="size-3.5" />
                        </Button>
                      </>
                    )}
                  </div>
                </TableCell>
              </TableRow>
            ))}
            {(fileList?.entries || []).length === 0 && (
              <TableRow>
                <TableCell colSpan={3} className="py-8 text-center text-xs text-muted-foreground">
                  {isFetching ? '读取目录中...' : '目录为空'}
                </TableCell>
              </TableRow>
            )}
          </TableBody>
        </Table>
      </div>

      {/* 重命名弹窗 */}
      <Dialog open={Boolean(renaming)} onOpenChange={(v) => !v && setRenaming(null)}>
        <DialogContent className="max-w-sm">
          <DialogHeader>
            <DialogTitle>重命名</DialogTitle>
          </DialogHeader>
          <Input value={renameTo} onChange={(e) => setRenameTo(e.target.value)} placeholder="新名称" />
          <DialogFooter>
            <Button variant="outline" onClick={() => setRenaming(null)}>
              取消
            </Button>
            <Button
              onClick={async () => {
                if (!renaming || !renameTo.trim()) return
                try {
                  await api.renameMachineFile(machineCode, { path: renaming.path, new_name: renameTo.trim() })
                  toast.success('重命名成功')
                  setRenaming(null)
                  void refetch()
                } catch (e) {
                  toast.error(e instanceof Error ? e.message : '重命名失败')
                }
              }}
            >
              确认
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
      {/* 独立文件预览弹窗（未由外部右侧分栏接管时启用） */}
      {!onPreviewFile && (
        <FileViewerDialog target={localPreview} onClose={() => setLocalPreview(null)} />
      )}
    </div>
  )
}
