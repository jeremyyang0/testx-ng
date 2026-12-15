import { useMemo, useRef, useState } from 'react'
import { Link } from 'react-router-dom'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  CheckCircle2,
  Copy,
  Download,
  Package,
  Pencil,
  RefreshCw,
  Star,
  Trash2,
  Upload,
} from 'lucide-react'
import { toast } from 'sonner'
import { api, formatBytes, formatTime } from '@/lib/api'
import { useAuth } from '@/app/auth'
import type { AgentRelease } from '@/lib/types'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Textarea } from '@/components/ui/textarea'
import { HelpTip } from '@/shared/help-tip'

const OS_SLOTS: Array<{ os: 'windows' | 'linux'; arch: 'amd64'; label: string; hint: string }> = [
  { os: 'windows', arch: 'amd64', label: 'Windows · amd64', hint: 'Win7 SP1 / Win10 / Win11 (x64)' },
  { os: 'linux', arch: 'amd64', label: 'Linux · amd64', hint: 'glibc 2.16+ / 麒麟 / 统信 UOS / Ubuntu' },
]

export default function AgentReleasesPage() {
  const qc = useQueryClient()
  const { can } = useAuth()
  const canUpload = can('post/api/v1/agent-releases/upload')
  const canUpdateNotes = can('put/api/v1/agent-releases/{version}')
  const canActivate = can('post/api/v1/agent-releases/{version}/activate')
  const canDelete = can('delete/api/v1/agent-releases/{version}')

  const { data: catalog, isFetching, refetch } = useQuery({
    queryKey: ['agent-releases'],
    queryFn: api.listAgentReleases,
  })

  const { data: updateCheck } = useQuery({
    queryKey: ['agent-updates-check'],
    queryFn: api.checkAgentUpdates,
  })

  const releases = catalog?.items || []
  const activeRelease = useMemo(
    () => releases.find((r) => r.is_active) || null,
    [releases],
  )
  const totalArtifacts = useMemo(
    () => releases.reduce((sum, r) => sum + (r.artifacts?.length || 0), 0),
    [releases],
  )

  // 上传版本包 Dialog 状态
  const [uploadOpen, setUploadOpen] = useState(false)
  const [uploadVersion, setUploadVersion] = useState('')
  const [uploadOs, setUploadOs] = useState<'windows' | 'linux'>('windows')
  const [uploadArch, setUploadArch] = useState('amd64')
  const [uploadNotes, setUploadNotes] = useState('')
  const [uploadSetActive, setUploadSetActive] = useState(true)
  const [uploadFile, setUploadFile] = useState<File | null>(null)
  const fileInputRef = useRef<HTMLInputElement | null>(null)

  // 编辑更新说明 Dialog 状态
  const [notesTarget, setNotesTarget] = useState<AgentRelease | null>(null)
  const [notesDraft, setNotesDraft] = useState('')

  const invalidateAll = () => {
    void qc.invalidateQueries({ queryKey: ['agent-releases'] })
    void qc.invalidateQueries({ queryKey: ['agent-updates-check'] })
    void qc.invalidateQueries({ queryKey: ['machines'] })
  }

  const uploadMutation = useMutation({
    mutationFn: () => {
      if (!uploadFile) throw new Error('请先选择要上传的二进制文件')
      return api.uploadAgentReleaseArtifact({
        version: uploadVersion.trim(),
        os: uploadOs,
        arch: uploadArch,
        notes: uploadNotes,
        set_active: uploadSetActive,
        file: uploadFile,
      })
    },
    onSuccess: (res) => {
      toast.success(`已校验并上传 v${res.release.version} (${res.artifact.os}/${res.artifact.arch})`)
      setUploadOpen(false)
      setUploadFile(null)
      invalidateAll()
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const activateMutation = useMutation({
    mutationFn: (version: string) => api.activateAgentRelease(version),
    onSuccess: (rel) => {
      toast.success(`已将 v${rel.version} 设为当前推荐版本`)
      invalidateAll()
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const saveNotesMutation = useMutation({
    mutationFn: () => {
      if (!notesTarget) throw new Error('未选中版本')
      return api.updateAgentReleaseNotes(notesTarget.version, notesDraft)
    },
    onSuccess: () => {
      toast.success('更新说明已保存')
      setNotesTarget(null)
      invalidateAll()
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteReleaseMutation = useMutation({
    mutationFn: (version: string) => api.deleteAgentRelease(version),
    onSuccess: (res) => {
      toast.success(res.message || '版本已删除')
      invalidateAll()
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteArtifactMutation = useMutation({
    mutationFn: ({ version, os, arch }: { version: string; os: string; arch: string }) =>
      api.deleteAgentReleaseArtifact(version, os, arch),
    onSuccess: (res) => {
      toast.success(res.message || '安装包已移除')
      invalidateAll()
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const openUploadDialog = (presetVersion = '', presetOs: 'windows' | 'linux' = 'windows') => {
    setUploadVersion(presetVersion)
    setUploadOs(presetOs)
    setUploadArch('amd64')
    setUploadFile(null)
    if (presetVersion) {
      const found = releases.find((r) => r.version === presetVersion)
      setUploadNotes(found?.notes || '')
      setUploadSetActive(Boolean(found?.is_active))
    } else {
      setUploadNotes('')
      setUploadSetActive(true)
    }
    setUploadOpen(true)
  }

  const copySha = async (sha: string) => {
    try {
      await navigator.clipboard.writeText(sha)
      toast.success('已复制 SHA-256 校验值')
    } catch {
      toast.error('复制失败，请手动复制')
    }
  }

  const upToDateCount = (updateCheck?.items || []).filter((i) => i.update_state === 'up_to_date').length
  const updatableCount = updateCheck?.updatable_count || 0

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      {/* 页头 */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2">
          <h1 className="text-2xl font-semibold tracking-tight">Agent 版本</h1>
          <HelpTip content="平台集中托管 PZAgent 发行二进制包（当前开放 Windows / Linux · amd64，数据模型已预留 arm64 扩展）。上传时服务端自动校验 PE/ELF 文件头并计算 SHA-256；标记为「当前推荐」的版本将作为测试机池默认下载版与更新检测基准。" />
        </div>
        <div className="flex items-center gap-2">
          <Button variant="outline" size="sm" onClick={() => refetch()} disabled={isFetching}>
            <RefreshCw className={`mr-1.5 size-4 ${isFetching ? 'animate-spin' : ''}`} /> 刷新
          </Button>
          {canUpload && (
            <Button size="sm" onClick={() => openUploadDialog()}>
              <Upload className="mr-1.5 size-4" /> 上传版本包
            </Button>
          )}
        </div>
      </div>

      {/* 顶部 4 格统计卡 */}
      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <Card>
          <CardContent className="p-4">
            <div className="text-xs text-muted-foreground">当前推荐版本</div>
            <div className="mt-1 font-mono text-2xl font-semibold">
              {activeRelease ? `v${activeRelease.version}` : '未设置'}
            </div>
            <div className="mt-1 text-xs text-muted-foreground">
              {activeRelease ? `发布于 ${formatTime(activeRelease.updated_at)}` : '上传首个安装包后自动启用'}
            </div>
          </CardContent>
        </Card>

        <Card>
          <CardContent className="p-4">
            <div className="text-xs text-muted-foreground">托管版本 / 平台产物</div>
            <div className="mt-1 text-2xl font-semibold tabular-nums">
              {releases.length}{' '}
              <span className="text-sm font-normal text-muted-foreground">/ {totalArtifacts} 包</span>
            </div>
            <div className="mt-1 text-xs text-muted-foreground">支持 Windows &amp; Linux · amd64（预留 arm64）</div>
          </CardContent>
        </Card>

        <Card>
          <CardContent className="p-4">
            <div className="text-xs text-muted-foreground">测试机版本状态</div>
            <div className="mt-1 flex items-baseline gap-2 text-2xl font-semibold tabular-nums">
              <span className="text-emerald-600 dark:text-emerald-400">{upToDateCount}</span>
              <span className="text-xs font-normal text-muted-foreground">最新 ·</span>
              <span className={updatableCount > 0 ? 'text-amber-600 dark:text-amber-400' : 'text-muted-foreground'}>
                {updatableCount}
              </span>
              <span className="text-xs font-normal text-muted-foreground">待更新</span>
            </div>
            <div className="mt-1 text-xs">
              <Link to="/test/machines" className="text-primary hover:underline">
                前往测试机池查看与升级 →
              </Link>
            </div>
          </CardContent>
        </Card>

        <Card>
          <CardContent className="p-4">
            <div className="text-xs text-muted-foreground">推荐版平台覆盖</div>
            <div className="mt-2 flex flex-wrap gap-1.5">
              {OS_SLOTS.map((slot) => {
                const exists = Boolean(
                  activeRelease?.artifacts?.some((a) => a.os === slot.os && a.arch === slot.arch),
                )
                return (
                  <Badge
                    key={`${slot.os}/${slot.arch}`}
                    variant={exists ? 'secondary' : 'outline'}
                    className={
                      exists
                        ? 'font-mono text-[11px] text-emerald-700 dark:text-emerald-300'
                        : 'font-mono text-[11px] text-amber-700 dark:text-amber-300'
                    }
                  >
                    {slot.os}/{slot.arch} {exists ? '✓' : '缺失'}
                  </Badge>
                )
              })}
              <Badge variant="outline" className="font-mono text-[11px] text-muted-foreground">
                arm64 预留
              </Badge>
            </div>
          </CardContent>
        </Card>
      </div>

      {/* 版本与 OS×Arch 产物矩阵列表 */}
      {releases.length === 0 ? (
        <Card>
          <CardContent className="flex flex-col items-center justify-center gap-3 py-16 text-center">
            <Package className="size-10 text-muted-foreground/50" />
            <div className="text-sm font-medium">尚未托管任何 PZAgent 版本包</div>
            {canUpload && (
              <Button size="sm" onClick={() => openUploadDialog()}>
                <Upload className="mr-1.5 size-4" /> 上传首个版本包
              </Button>
            )}
          </CardContent>
        </Card>
      ) : (
        <div className="space-y-4">
          {releases.map((rel) => {
            const hasArtifacts = (rel.artifacts || []).length > 0
            return (
              <Card key={rel.version} className={rel.is_active ? 'border-primary/60' : ''}>
                <div className="flex flex-wrap items-start justify-between gap-3 border-b px-5 py-4">
                  <div className="min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="font-mono text-base font-semibold">v{rel.version}</span>
                      {rel.is_active ? (
                        <Badge className="gap-1">
                          <CheckCircle2 className="size-3" /> 当前推荐版本
                        </Badge>
                      ) : (
                        <Badge variant="secondary">历史版本</Badge>
                      )}
                      <span className="text-xs text-muted-foreground">
                        {formatTime(rel.created_at)}
                        {rel.published_by ? ` · ${rel.published_by}` : ''}
                      </span>
                    </div>
                    <div className="text-xs text-muted-foreground">{rel.notes || '暂无更新说明'}</div>
                  </div>

                  <div className="flex flex-wrap items-center gap-1.5">
                    {canActivate && !rel.is_active && (
                      <Button
                        size="sm"
                        variant="outline"
                        disabled={!hasArtifacts || activateMutation.isPending}
                        onClick={() => activateMutation.mutate(rel.version)}
                      >
                        <Star className="mr-1 size-3.5" /> 设为推荐版本
                      </Button>
                    )}
                    {canUpdateNotes && (
                      <Button
                        size="sm"
                        variant="outline"
                        onClick={() => {
                          setNotesTarget(rel)
                          setNotesDraft(rel.notes || '')
                        }}
                      >
                        <Pencil className="mr-1 size-3.5" /> 编辑说明
                      </Button>
                    )}
                    {canUpload && (
                      <Button size="sm" variant="outline" onClick={() => openUploadDialog(rel.version)}>
                        <Upload className="mr-1 size-3.5" /> 补传/替换包
                      </Button>
                    )}
                    {canDelete && (
                      <Button
                        size="sm"
                        variant="ghost"
                        className="text-destructive hover:text-destructive"
                        disabled={(rel.is_active && releases.length > 1) || deleteReleaseMutation.isPending}
                        title={
                          rel.is_active && releases.length > 1
                            ? '当前推荐版本不可直接删除，请先切换其他版本为推荐版本'
                            : '删除该版本及所有安装包'
                        }
                        onClick={() => {
                          if (window.confirm(`确认删除托管版本 v${rel.version} 及其全部二进制文件？`)) {
                            deleteReleaseMutation.mutate(rel.version)
                          }
                        }}
                      >
                        <Trash2 className="size-3.5" />
                      </Button>
                    )}
                  </div>
                </div>

                <CardContent className="grid gap-3 p-4 md:grid-cols-2">
                  {OS_SLOTS.map((slot) => {
                    const art = (rel.artifacts || []).find((a) => a.os === slot.os && a.arch === slot.arch)
                    if (!art) {
                      return (
                        <div
                          key={`${slot.os}/${slot.arch}`}
                          className="flex items-center justify-between gap-2 rounded-lg border border-dashed bg-muted/20 p-3.5 text-xs"
                        >
                          <div>
                            <div className="font-medium">{slot.label}</div>
                            <div className="mt-0.5 text-muted-foreground">尚未上传该平台安装包</div>
                          </div>
                          {canUpload && (
                            <Button
                              size="sm"
                              variant="outline"
                              onClick={() => openUploadDialog(rel.version, slot.os)}
                            >
                              上传
                            </Button>
                          )}
                        </div>
                      )
                    }
                    const downloadHref = api.agentReleaseDownloadUrl(rel.version, art.os, art.arch)
                    return (
                      <div
                        key={art.id}
                        className="space-y-2 rounded-lg border bg-muted/15 p-3.5 text-xs"
                      >
                        <div className="flex items-start justify-between gap-2">
                          <div className="min-w-0">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <Badge variant="secondary" className="font-mono text-[11px]">
                                {slot.label}
                              </Badge>
                              <span className="text-muted-foreground">{formatBytes(art.size_bytes)}</span>
                              <span className="text-muted-foreground">· 下载 {art.download_count} 次</span>
                            </div>
                            <div className="mt-1 truncate font-mono font-medium" title={art.filename}>
                              {art.filename}
                            </div>
                          </div>
                          <div className="flex shrink-0 items-center gap-1">
                            <Button size="sm" variant="outline" className="h-7 px-2 text-xs" asChild>
                              <a href={downloadHref} download={art.filename}>
                                <Download className="mr-1 size-3" /> 下载
                              </a>
                            </Button>
                            {canDelete && (
                              <Button
                                size="icon"
                                variant="ghost"
                                className="size-7 text-destructive hover:text-destructive"
                                title="移除此平台安装包"
                                disabled={deleteArtifactMutation.isPending}
                                onClick={() => {
                                  if (window.confirm(`确认移除 v${rel.version} 的 ${art.os}/${art.arch} 安装包？`)) {
                                    deleteArtifactMutation.mutate({
                                      version: rel.version,
                                      os: art.os,
                                      arch: art.arch,
                                    })
                                  }
                                }}
                              >
                                <Trash2 className="size-3.5" />
                              </Button>
                            )}
                          </div>
                        </div>
                        <div className="flex items-center justify-between gap-2 rounded border bg-background px-2.5 py-1.5 font-mono text-[11px] text-muted-foreground">
                          <span className="truncate" title={art.sha256}>
                            SHA-256: {art.sha256}
                          </span>
                          <Button
                            size="sm"
                            variant="ghost"
                            className="h-5 shrink-0 px-1.5 text-[11px]"
                            onClick={() => void copySha(art.sha256)}
                          >
                            <Copy className="mr-1 size-3" /> 复制
                          </Button>
                        </div>
                      </div>
                    )
                  })}
                </CardContent>
              </Card>
            )
          })}
        </div>
      )}

      {/* 上传 / 替换版本包弹窗 */}
      <Dialog open={uploadOpen} onOpenChange={setUploadOpen}>
        <DialogContent className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>上传 PZAgent 版本包</DialogTitle>
          </DialogHeader>
          <div className="space-y-4 py-1 text-xs">
            <div className="grid gap-3 sm:grid-cols-3">
              <div className="space-y-1.5">
                <Label className="inline-flex items-center gap-1">
                  版本号
                  <HelpTip content="符合 SemVer 规范（如 1.0.0 或 1.0.1），同一版本号下可分别上传 Windows 与 Linux 安装包。" />
                </Label>
                <Input
                  value={uploadVersion}
                  onChange={(e) => setUploadVersion(e.target.value)}
                  placeholder="如 1.0.0"
                  className="font-mono"
                />
              </div>
              <div className="space-y-1.5">
                <Label>目标系统</Label>
                <Select value={uploadOs} onValueChange={(v) => setUploadOs(v as 'windows' | 'linux')}>
                  <SelectTrigger>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="windows">Windows</SelectItem>
                    <SelectItem value="linux">Linux</SelectItem>
                  </SelectContent>
                </Select>
              </div>
              <div className="space-y-1.5">
                <Label className="inline-flex items-center gap-1">
                  CPU 架构
                  <HelpTip content="当前开放 amd64 (x86_64)，arm64 架构已预留将在后续版本开放。" />
                </Label>
                <Select value={uploadArch} onValueChange={setUploadArch}>
                  <SelectTrigger className="font-mono">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="amd64">amd64</SelectItem>
                    <SelectItem value="arm64" disabled>
                      arm64（预留）
                    </SelectItem>
                  </SelectContent>
                </Select>
              </div>
            </div>

            <div className="space-y-1.5">
              <Label className="inline-flex items-center gap-1">
                二进制文件
                <HelpTip content="服务端自动校验 Windows PE (MZ) 或 Linux ELF 文件头，并自动计算 64 位 SHA-256 校验值。" />
              </Label>
              <input
                ref={fileInputRef}
                type="file"
                className="hidden"
                onChange={(e) => setUploadFile(e.target.files?.[0] || null)}
              />
              <button
                type="button"
                onClick={() => fileInputRef.current?.click()}
                className="flex w-full flex-col items-center justify-center gap-1.5 rounded-lg border-2 border-dashed bg-muted/20 px-4 py-6 text-center transition-colors hover:border-primary/60 hover:bg-muted/35"
              >
                <Upload className="size-5 text-muted-foreground" />
                {uploadFile ? (
                  <>
                    <div className="font-mono font-medium">{uploadFile.name}</div>
                    <div className="text-muted-foreground">{formatBytes(uploadFile.size)} · 点击重新选择</div>
                  </>
                ) : (
                  <div className="text-muted-foreground">
                    点击选择 {uploadOs === 'windows' ? 'pzagent-windows-x86_64.exe' : 'pzagent-linux-x86_64'} 二进制文件
                  </div>
                )}
              </button>
            </div>

            <div className="space-y-1.5">
              <Label>更新说明（可选）</Label>
              <Textarea
                rows={3}
                value={uploadNotes}
                onChange={(e) => setUploadNotes(e.target.value)}
                placeholder="简要说明本版本新增特性或缺陷修复..."
              />
            </div>

            <label className="flex cursor-pointer items-center gap-2.5 rounded-lg border px-3 py-2.5">
              <Checkbox checked={uploadSetActive} onCheckedChange={(v) => setUploadSetActive(Boolean(v))} />
              <span>上传后设为全站「当前推荐版本」</span>
            </label>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setUploadOpen(false)}>
              取消
            </Button>
            <Button
              onClick={() => uploadMutation.mutate()}
              disabled={uploadMutation.isPending || !uploadVersion.trim() || !uploadFile}
            >
              {uploadMutation.isPending ? '上传校验中...' : '校验并上传'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 编辑更新说明弹窗 */}
      <Dialog open={Boolean(notesTarget)} onOpenChange={(v) => !v && setNotesTarget(null)}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>编辑更新说明 · v{notesTarget?.version}</DialogTitle>
          </DialogHeader>
          <div className="py-1">
            <Textarea
              rows={4}
              value={notesDraft}
              onChange={(e) => setNotesDraft(e.target.value)}
              placeholder="输入版本更新日志..."
            />
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setNotesTarget(null)}>
              取消
            </Button>
            <Button onClick={() => saveNotesMutation.mutate()} disabled={saveNotesMutation.isPending}>
              {saveNotesMutation.isPending ? '保存中...' : '保存'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
