import { useEffect, useMemo, useState } from 'react'
import { Link } from 'react-router-dom'
import { useQuery } from '@tanstack/react-query'
import { CheckCircle2, Copy, Download } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatBytes } from '@/lib/api'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { HelpTip } from '@/shared/help-tip'

export function MachineRegistrationDialog({
  open,
  onOpenChange,
  defaultOs = 'windows',
}: {
  open: boolean
  onOpenChange: (v: boolean) => void
  defaultOs?: 'windows' | 'linux'
}) {
  const { data: catalog } = useQuery({
    queryKey: ['agent-releases'],
    queryFn: api.listAgentReleases,
    enabled: open,
  })

  const [os, setOs] = useState<'windows' | 'linux'>(defaultOs)
  const [arch, setArch] = useState('amd64')
  const [version, setVersion] = useState('')

  useEffect(() => {
    if (open) {
      setOs(defaultOs)
    }
  }, [open, defaultOs])

  const releases = catalog?.items || []
  const activeVersion = catalog?.active_version || releases[0]?.version || ''

  useEffect(() => {
    if (!version && activeVersion) {
      setVersion(activeVersion)
    } else if (version && releases.length > 0 && !releases.some((r) => r.version === version)) {
      setVersion(activeVersion)
    }
  }, [activeVersion, releases, version])

  const selectedRelease = useMemo(
    () => releases.find((r) => r.version === version) || releases.find((r) => r.is_active) || releases[0] || null,
    [releases, version],
  )
  const artifact = useMemo(
    () => selectedRelease?.artifacts?.find((a) => a.os === os && a.arch === arch) || null,
    [selectedRelease, os, arch],
  )

  const origin = useMemo(() => {
    const browserOrigin = typeof window !== 'undefined' ? window.location.origin : ''
    const cfgBase = (catalog?.public_base_url || '').replace(/\/+$/, '')
    const isLoopback = (u: string) =>
      u.includes('://127.0.0.1') || u.includes('://localhost') || u.includes('://[::1]')
    if (cfgBase && !isLoopback(cfgBase)) return cfgBase
    if (browserOrigin) return browserOrigin
    return cfgBase || 'http://<testx-ng-host>:18090'
  }, [catalog?.public_base_url])

  const downloadPath = selectedRelease ? api.agentReleaseDownloadUrl(selectedRelease.version, os, arch) : ''
  const fullDownloadUrl = downloadPath ? `${origin}${downloadPath}` : `${origin}/api/v1/agent-releases/latest/download?os=${os}&arch=${arch}`

  const installCmd =
    os === 'windows'
      ? `# PowerShell 终端执行：从平台下载并注册登录自启服务（保留交互桌面会话）
New-Item -ItemType Directory -Force -Path "C:\\pzagent" | Out-Null
Invoke-WebRequest -Uri "${fullDownloadUrl}" -OutFile "C:\\pzagent\\pzagent.exe"
C:\\pzagent\\pzagent.exe service install --platform-url "${origin}" --api-port 19700 --start-now`
      : `# Linux 终端执行：从平台下载并注册 systemd 服务（兼容 glibc 2.16+ / 麒麟 / UOS）
curl -fsSL "${fullDownloadUrl}" -o /usr/local/bin/pzagent
chmod +x /usr/local/bin/pzagent
/usr/local/bin/pzagent service install --platform-url "${origin}" --api-port 19700 --start-now`

  const copy = async (text: string, label: string) => {
    try {
      await navigator.clipboard.writeText(text)
      toast.success(label)
    } catch {
      toast.error('复制失败，请手动选中复制')
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[90vh] overflow-x-hidden overflow-y-auto sm:max-w-3xl">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-1.5 pr-6">
            下载 PZAgent 与测试机接入
            <HelpTip content="从平台托管仓库直接按系统与架构下载对应单二进制文件；下载接口免登录开放，便于测试机直接 curl / Invoke-WebRequest 拉取并安装自启服务。" />
          </DialogTitle>
        </DialogHeader>

        <div className="min-w-0 space-y-4 py-1 text-xs">
          {/* 系统 / 架构 / 版本选择条 */}
          <div className="grid gap-3 sm:grid-cols-3">
            <div className="min-w-0 space-y-1.5">
              <Label>操作系统</Label>
              <div className="grid grid-cols-2 gap-1.5">
                <Button
                  type="button"
                  size="sm"
                  variant={os === 'windows' ? 'default' : 'outline'}
                  className="h-9 text-xs"
                  onClick={() => setOs('windows')}
                >
                  Windows
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant={os === 'linux' ? 'default' : 'outline'}
                  className="h-9 text-xs"
                  onClick={() => setOs('linux')}
                >
                  Linux
                </Button>
              </div>
            </div>

            <div className="min-w-0 space-y-1.5">
              <Label className="inline-flex items-center gap-1">
                CPU 架构
                <HelpTip content="当前仅开放 amd64 (x86_64)，arm64 已预留后续版本支持。" />
              </Label>
              <Select value={arch} onValueChange={setArch}>
                <SelectTrigger className="h-9 w-full font-mono text-xs">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="amd64">amd64 (x86_64)</SelectItem>
                  <SelectItem value="arm64" disabled>
                    arm64（预留）
                  </SelectItem>
                </SelectContent>
              </Select>
            </div>

            <div className="min-w-0 space-y-1.5">
              <Label>发行版本</Label>
              <Select
                value={selectedRelease?.version || '__none__'}
                onValueChange={(v) => v !== '__none__' && setVersion(v)}
                disabled={releases.length === 0}
              >
                <SelectTrigger className="h-9 w-full font-mono text-xs">
                  <SelectValue placeholder="暂无托管版本" />
                </SelectTrigger>
                <SelectContent>
                  {releases.length === 0 ? (
                    <SelectItem value="__none__">尚未上传版本</SelectItem>
                  ) : (
                    releases.map((r) => (
                      <SelectItem key={r.version} value={r.version} className="font-mono">
                        v{r.version}
                        {r.is_active ? '（推荐）' : ''}
                      </SelectItem>
                    ))
                  )}
                </SelectContent>
              </Select>
            </div>
          </div>

          {/* 托管二进制下载卡片 */}
          {artifact && selectedRelease ? (
            <div className="min-w-0 space-y-2.5 rounded-lg border bg-muted/20 p-3.5">
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div className="min-w-0 flex-1 space-y-1">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="break-all font-mono text-sm font-semibold">{artifact.filename}</span>
                    {selectedRelease.is_active && (
                      <Badge variant="secondary" className="gap-1 text-[10px]">
                        <CheckCircle2 className="size-3 text-emerald-600" /> 当前推荐
                      </Badge>
                    )}
                  </div>
                  <div className="text-muted-foreground">
                    大小：{formatBytes(artifact.size_bytes)} · 适用：
                    {os === 'windows' ? 'Windows 7 SP1 / 10 / 11 (x64)' : 'Linux glibc 2.16+ / 麒麟 / 统信 UOS'}
                  </div>
                </div>
                <Button size="sm" className="shrink-0" asChild>
                  <a href={downloadPath} download={artifact.filename}>
                    <Download className="mr-1.5 size-3.5" /> 立即下载
                  </a>
                </Button>
              </div>
              <div className="flex min-w-0 items-center justify-between gap-2 rounded border bg-background px-2.5 py-1.5 font-mono text-[11px] text-muted-foreground">
                <span className="min-w-0 flex-1 truncate" title={artifact.sha256}>
                  SHA-256: {artifact.sha256}
                </span>
                <Button
                  size="sm"
                  variant="ghost"
                  className="h-5 shrink-0 px-1.5 text-[11px]"
                  onClick={() => void copy(artifact.sha256, '已复制 SHA-256')}
                >
                  <Copy className="mr-1 size-3" /> 复制
                </Button>
              </div>
              {selectedRelease.notes && (
                <div className="text-muted-foreground">更新说明：{selectedRelease.notes}</div>
              )}
            </div>
          ) : (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-dashed bg-muted/20 px-4 py-3.5 text-muted-foreground">
              <span>
                {releases.length === 0
                  ? '平台尚未托管任何 PZAgent 二进制安装包。'
                  : `版本 v${selectedRelease?.version} 暂未上传 ${os}/${arch} 安装包。`}
              </span>
              <Link
                to="/system/agent-releases"
                onClick={() => onOpenChange(false)}
                className="font-medium text-primary hover:underline"
              >
                前往「Agent 版本」上传 →
              </Link>
            </div>
          )}

          {/* 一键安装与自启命令 */}
          <div className="min-w-0 space-y-2">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <Label>一键下载并注册开机自启命令</Label>
              <Button size="sm" variant="outline" className="h-7 shrink-0 text-xs" onClick={() => void copy(installCmd, '已复制接入命令')}>
                <Copy className="mr-1.5 size-3.5" /> 复制命令
              </Button>
            </div>
            <pre className="w-full max-w-full overflow-x-hidden whitespace-pre-wrap [overflow-wrap:anywhere] rounded-lg border bg-zinc-950 p-3 font-mono text-xs leading-relaxed text-zinc-100">
              {installCmd}
            </pre>
          </div>
        </div>
      </DialogContent>
    </Dialog>
  )
}
