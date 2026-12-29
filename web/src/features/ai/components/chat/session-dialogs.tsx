import { useRef, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { Check, Copy, ExternalLink, Globe, Link2Off, LoaderCircle, RefreshCw, Share2 } from 'lucide-react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { copyTextToClipboard } from '@/lib/clipboard'
import { cn } from '@/lib/utils'
import { ImageLightboxDialog } from '@/shared/image-lightbox'
import { DocumentViewerDialog, type DocumentViewerTarget } from '@/features/knowledge/viewer-dialog'
import type { KbEvidenceItem } from '@/features/knowledge/types'
import { aiApi } from '../../api'
import type { FileViewerTarget } from '../../file-viewer-utils'
import type {
  McpServerRecord,
  SkillRecord,
  SubagentRunRecord,
  UserWorkspacePrefs,
  WorkspaceSkillsSnapshot,
} from '../../types'
import { FileViewerDialog } from '../file-viewer-pane'
import { McpDialog, SkillsDialog } from '../skills-mcp-modals'
import { MachineViewerDialog, SubagentViewerDialog } from './subagent-side-pane'

export function SessionDialogs({
  isDock,
  sessionId,
  shareToken,
  shareOpen,
  onShareOpenChange,
  renameOpen,
  onRenameOpenChange,
  renameValue,
  onRenameValueChange,
  previewImg,
  onClosePreviewImg,
  environmentOpen,
  onEnvironmentOpenChange,
  skillsInitialFilter = 'all',
  skills,
  workspaceSkills = null,
  refreshingWorkspaceSkills = false,
  mcpServers,
  prefs,
  allowUserSkills,
  allowUserMcp,
  onRefreshWorkspaceSkills,
  onToggleWorkspaceSkill,
  kbViewerTarget,
  onCloseKbViewer,
  activeDockSubagent,
  activeDockMachineCode,
  activeDockFile,
  defaultWorkDir,
  clockOffsetMs = 0,
  evidences,
  onEvidenceClick,
  onCloseDockSubagent,
  onCloseDockMachine,
  onCloseDockFile,
  onOpenMachine,
  onOpenFile,
  onLinkClick,
  onRefreshBootstrap,
}: {
  isDock: boolean
  sessionId: string | null
  shareToken: string | null
  shareOpen: boolean
  onShareOpenChange: (open: boolean) => void
  renameOpen: boolean
  onRenameOpenChange: (open: boolean) => void
  renameValue: string
  onRenameValueChange: (val: string) => void
  previewImg: { url: string; title: string } | null
  onClosePreviewImg: () => void
  environmentOpen: 'skills' | 'mcp' | null
  onEnvironmentOpenChange: (tab: 'skills' | 'mcp' | null) => void
  skillsInitialFilter?: 'all' | 'workspace' | 'user' | 'global'
  skills: { global: SkillRecord[]; user: SkillRecord[] }
  workspaceSkills?: WorkspaceSkillsSnapshot | null
  refreshingWorkspaceSkills?: boolean
  mcpServers: { global: McpServerRecord[]; user: McpServerRecord[] }
  prefs: UserWorkspacePrefs
  allowUserSkills: boolean
  allowUserMcp: boolean
  onRefreshWorkspaceSkills?: () => void
  onToggleWorkspaceSkill?: (skillId: string, enable: boolean) => Promise<void>
  kbViewerTarget: DocumentViewerTarget | null
  onCloseKbViewer: () => void
  activeDockSubagent?: SubagentRunRecord | null
  activeDockMachineCode?: string | null
  activeDockFile?: FileViewerTarget | null
  defaultWorkDir?: string | null
  clockOffsetMs?: number
  evidences?: Record<string, KbEvidenceItem>
  onEvidenceClick?: (
    ev: KbEvidenceItem,
    ctx?: { claimText?: string; messageHint?: string },
  ) => void
  onCloseDockSubagent?: () => void
  onCloseDockMachine?: () => void
  onCloseDockFile?: () => void
  onOpenMachine?: (machineCode: string) => void
  onOpenFile?: (target: Omit<FileViewerTarget, 'navigationSeq'>) => void
  onLinkClick?: (href: string) => void
  onRefreshBootstrap?: () => void
}) {
  const qc = useQueryClient()
  const [shareLoading, setShareLoading] = useState(false)
  const [shareCopied, setShareCopied] = useState(false)
  const shareInputRef = useRef<HTMLInputElement>(null)

  const shareUrl = shareToken ? `${window.location.origin}/share/ai/${encodeURIComponent(shareToken)}` : ''

  const handleCopyShareUrl = async (urlToCopy: string, silentError = false): Promise<boolean> => {
    if (!urlToCopy) return false
    try {
      await copyTextToClipboard(urlToCopy)
      setShareCopied(true)
      toast.success('已复制免登录分享链接')
      window.setTimeout(() => setShareCopied(false), 1800)
      return true
    } catch {
      const inputEl = shareInputRef.current
      if (inputEl) {
        inputEl.focus()
        inputEl.select()
        inputEl.setSelectionRange(0, urlToCopy.length)
      }
      if (!silentError) {
        toast.error('复制失败，已自动选中链接，请按 Ctrl+C 复制')
      }
      return false
    }
  }

  const handleCreateOrRegenerateShare = async (regenerate = false) => {
    if (!sessionId || shareLoading) return
    setShareLoading(true)
    try {
      const res = await aiApi.createShare(sessionId, regenerate)
      void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
      void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
      onRefreshBootstrap?.()
      const fullUrl = `${window.location.origin}${res.share_path}`
      const copied = await handleCopyShareUrl(fullUrl, true)
      if (!copied) {
        toast.success(regenerate ? '已重置分享链接，请点击「复制链接」' : '已生成分享链接，请点击「复制链接」')
      }
    } catch (err) {
      toast.error((err as Error).message || '生成分享链接失败')
    } finally {
      setShareLoading(false)
    }
  }

  const handleRevokeShare = async () => {
    if (!sessionId || shareLoading) return
    setShareLoading(true)
    try {
      await aiApi.revokeShare(sessionId)
      void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
      void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
      onRefreshBootstrap?.()
      toast.success('已停止分享，原链接立即失效')
    } catch (err) {
      toast.error((err as Error).message || '取消分享失败')
    } finally {
      setShareLoading(false)
    }
  }

  return (
    <>
      <ImageLightboxDialog
        open={Boolean(previewImg)}
        src={previewImg?.url ?? ''}
        title={previewImg?.title}
        downloadName={previewImg?.title}
        testId="chat-image-lightbox"
        onOpenChange={(v) => !v && onClosePreviewImg()}
      />

      <Dialog open={shareOpen} onOpenChange={onShareOpenChange}>
        <DialogContent className="sm:max-w-lg" data-testid="share-session-dialog">
          <DialogHeader>
            <DialogTitle className="flex items-center gap-2">
              <Globe className="size-4 text-primary" />
              分享 AI 对话
            </DialogTitle>
            <DialogDescription>
              开启公开链接后，任何拿到该链接的人都无需登录即可只读查看本次对话内容（含思考/工具过程、图表、截图与生成的可下载文件），可随时重置或停止分享。
            </DialogDescription>
          </DialogHeader>
          {shareToken ? (
            <div className="space-y-4">
              <div className="flex items-center gap-2">
                <Input
                  ref={shareInputRef}
                  readOnly
                  value={shareUrl}
                  onFocus={(e) => e.currentTarget.select()}
                  className="font-mono text-xs"
                  data-testid="share-session-url-input"
                />
                <Button
                  type="button"
                  size="sm"
                  className="shrink-0 gap-1.5"
                  onClick={() => void handleCopyShareUrl(shareUrl)}
                >
                  {shareCopied ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
                  <span>{shareCopied ? '已复制' : '复制链接'}</span>
                </Button>
              </div>
              <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
                <div className="flex items-center gap-1.5">
                  <span className="size-2 rounded-full bg-emerald-500" />
                  <span>公开分享已开启（免鉴权只读）</span>
                </div>
                <div className="flex items-center gap-1.5">
                  <Button type="button" variant="ghost" size="sm" className="h-7 gap-1 px-2 text-xs" asChild>
                    <a href={shareUrl} target="_blank" rel="noreferrer">
                      <ExternalLink className="size-3.5" />
                      新窗口预览
                    </a>
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    className="h-7 gap-1 px-2 text-xs"
                    disabled={shareLoading}
                    onClick={() => void handleCreateOrRegenerateShare(true)}
                  >
                    <RefreshCw className={cn('size-3.5', shareLoading && 'animate-spin')} />
                    重置链接
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    className="h-7 gap-1 px-2 text-xs text-destructive hover:text-destructive"
                    disabled={shareLoading}
                    onClick={() => void handleRevokeShare()}
                  >
                    <Link2Off className="size-3.5" />
                    停止分享
                  </Button>
                </div>
              </div>
            </div>
          ) : (
            <div className="flex flex-col gap-3 rounded-lg border border-dashed bg-muted/30 p-4 text-xs text-muted-foreground">
              <p>当前会话仅你自己可见。点击下方按钮生成一条免登录只读分享链接并自动复制到剪贴板。</p>
              <div className="flex justify-end gap-2">
                <Button type="button" variant="outline" size="sm" onClick={() => onShareOpenChange(false)}>
                  取消
                </Button>
                <Button
                  type="button"
                  size="sm"
                  className="gap-1.5"
                  disabled={shareLoading}
                  onClick={() => void handleCreateOrRegenerateShare(false)}
                >
                  {shareLoading ? <LoaderCircle className="size-3.5 animate-spin" /> : <Share2 className="size-3.5" />}
                  <span>生成并复制分享链接</span>
                </Button>
              </div>
            </div>
          )}
        </DialogContent>
      </Dialog>

      <Dialog open={renameOpen} onOpenChange={onRenameOpenChange}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>重命名会话</DialogTitle>
            <DialogDescription className="sr-only">输入新的会话标题</DialogDescription>
          </DialogHeader>
          <form
            className="space-y-4"
            onSubmit={async (e) => {
              e.preventDefault()
              if (!sessionId || !renameValue.trim()) return
              try {
                await aiApi.patchSession(sessionId, { title: renameValue.trim() })
                onRenameOpenChange(false)
                void qc.invalidateQueries({ queryKey: ['ai-session-detail', sessionId] })
                void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
                toast.success('会话名称已更新')
              } catch (err) {
                toast.error((err as Error).message)
              }
            }}
          >
            <Input
              autoFocus
              maxLength={200}
              value={renameValue}
              onChange={(e) => onRenameValueChange(e.target.value)}
              placeholder="输入新的会话标题"
            />
            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" onClick={() => onRenameOpenChange(false)}>
                取消
              </Button>
              <Button type="submit" disabled={!renameValue.trim()}>
                保存
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>

      <SkillsDialog
        open={environmentOpen === 'skills'}
        onOpenChange={(o) => onEnvironmentOpenChange(o ? 'skills' : null)}
        sessionId={sessionId}
        skills={skills}
        workspaceSkills={workspaceSkills}
        initialFilter={skillsInitialFilter}
        refreshingWorkspaceSkills={refreshingWorkspaceSkills}
        prefs={prefs}
        allowUserSkills={allowUserSkills}
        onChanged={() => {
          onRefreshBootstrap?.()
          void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
        }}
        onRefreshWorkspaceSkills={onRefreshWorkspaceSkills}
        onToggleWorkspaceSkill={onToggleWorkspaceSkill}
      />
      <McpDialog
        open={environmentOpen === 'mcp'}
        onOpenChange={(o) => onEnvironmentOpenChange(o ? 'mcp' : null)}
        servers={mcpServers}
        prefs={prefs}
        allowUserMcp={allowUserMcp}
        onChanged={() => {
          onRefreshBootstrap?.()
          void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
        }}
      />
      {isDock && <DocumentViewerDialog target={kbViewerTarget} onClose={onCloseKbViewer} />}
      {isDock && (
        <SubagentViewerDialog
          run={activeDockSubagent ?? null}
          clockOffsetMs={clockOffsetMs}
          evidences={evidences}
          onEvidenceClick={onEvidenceClick}
          onClose={() => onCloseDockSubagent?.()}
          onLinkClick={onLinkClick}
          onOpenMachine={onOpenMachine}
          onOpenFile={onOpenFile}
          defaultWorkDir={defaultWorkDir}
        />
      )}
      {isDock && (
        <MachineViewerDialog
          machineCode={activeDockMachineCode ?? null}
          onClose={() => onCloseDockMachine?.()}
        />
      )}
      {isDock && (
        <FileViewerDialog
          target={activeDockFile ?? null}
          onClose={() => onCloseDockFile?.()}
          onOpenMachine={onOpenMachine}
        />
      )}
    </>
  )
}
