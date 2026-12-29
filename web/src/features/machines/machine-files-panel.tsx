import { useRef, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import {
  ArrowUp,
  Download,
  Eye,
  Folder,
  FolderPlus,
  HardDrive,
  Pencil,
  RefreshCw,
  Shield,
  Trash2,
  Upload,
} from 'lucide-react'
import { toast } from 'sonner'
import { api, formatBytes } from '@/lib/api'
import { useAuth } from '@/app/auth'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { FileViewerDialog } from '@/features/ai/components/file-viewer-pane'
import { makeRemoteFileTarget, type FileViewerTarget } from '@/features/ai/file-viewer-utils'
import { FileIcon } from '@/features/knowledge/file-icon'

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
  const uploadInputRef = useRef<HTMLInputElement | null>(null)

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
              className="hidden"
              onChange={async (e) => {
                const file = e.target.files?.[0]
                if (!file) return
                const dir = fileList?.path && fileList.path !== '__computer__' ? fileList.path : ''
                try {
                  await api.uploadMachineFile(machineCode, dir, file)
                  toast.success(`已上传 ${file.name}`)
                  void refetch()
                } catch (err) {
                  toast.error(err instanceof Error ? err.message : '上传失败')
                } finally {
                  e.target.value = ''
                }
              }}
            />
            <Button size="sm" className="h-8 px-2.5 text-xs" onClick={() => uploadInputRef.current?.click()}>
              <Upload className="mr-1 size-3.5" /> 上传
            </Button>
          </>
        )}
      </div>

      {/* 目录列表 */}
      <div className="flex-1 overflow-auto rounded-lg border">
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
