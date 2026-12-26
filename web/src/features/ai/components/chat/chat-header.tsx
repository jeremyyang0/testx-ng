import type { ReactNode } from 'react'
import { useNavigate } from 'react-router-dom'
import {
  Check,
  ChevronDown,
  Copy,
  Download,
  Folder,
  GitBranch,
  Maximize2,
  MessageSquarePlus,
  Minimize2,
  Monitor,
  MoreHorizontal,
  Pencil,
  Share2,
  X,
} from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Separator } from '@/components/ui/separator'
import { SidebarTrigger } from '@/components/ui/sidebar'
import { cn } from '@/lib/utils'
import { PetAvatar } from '../../page-pet'
import type { AiSessionRecord } from '../../types'
import { workDirLabel } from './composer-target-bar'

export function ChatHeader({
  isDock,
  sessionId,
  sessionMeta,
  sessions,
  agentName,
  effectiveModelName,
  archived,
  running,
  compacting,
  shareToken,
  activeMachineCode,
  mobileSessionsTrigger,
  closeDock,
  onSelectSession,
  onCreateNewSession,
  onOpenMachine,
  onOpenShare,
  onOpenRename,
  onCompact,
  onFork,
  onClone,
  onExport,
}: {
  isDock: boolean
  sessionId: string | null
  sessionMeta: AiSessionRecord | null
  sessions: AiSessionRecord[]
  agentName: string
  effectiveModelName: string
  archived: boolean
  running: boolean
  compacting: boolean
  shareToken: string | null
  activeMachineCode?: string | null
  mobileSessionsTrigger?: ReactNode
  closeDock: () => void
  onSelectSession?: (id: string) => void
  onCreateNewSession?: () => Promise<void>
  onOpenMachine?: (machineCode: string) => void
  onOpenShare: () => void
  onOpenRename: () => void
  onCompact: () => void
  onFork: () => void
  onClone: () => void
  onExport: () => void
}) {
  const navigate = useNavigate()

  if (isDock) {
    return (
      <header className="flex h-12 shrink-0 items-center justify-between gap-2 border-b px-3" data-testid="dock-header">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <PetAvatar className="size-6 shrink-0" />
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <button
                type="button"
                aria-label="切换伴随会话"
                className="flex min-w-0 items-center gap-1 rounded-md px-1.5 py-1 text-left text-xs font-medium text-foreground transition-colors hover:bg-muted"
              >
                <span className="truncate">{sessionMeta?.title || '伴随智测'}</span>
                <ChevronDown className="size-3 shrink-0 text-muted-foreground" />
              </button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start" className="w-60 p-1">
              <DropdownMenuItem onSelect={() => void onCreateNewSession?.()}>
                <MessageSquarePlus className="size-3.5" />
                <span>新建会话</span>
              </DropdownMenuItem>
              <DropdownMenuLabel className="px-2 py-1 text-[11px] font-normal text-muted-foreground">
                最近对话
              </DropdownMenuLabel>
              {sessions.slice(0, 8).map((item) => (
                <DropdownMenuItem
                  key={item.id}
                  onSelect={() => onSelectSession?.(item.id)}
                  className="flex items-center justify-between gap-2 text-xs"
                >
                  <span className="truncate">{item.title}</span>
                  {item.id === sessionId && <Check className="size-3.5 shrink-0 text-primary" />}
                </DropdownMenuItem>
              ))}
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
        <div className="flex shrink-0 items-center gap-0.5">
          {sessionMeta?.target_machine_code && onOpenMachine && (
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={`预览测试机 ${sessionMeta.target_machine_code}`}
              title={`预览测试机 ${sessionMeta.target_machine_code}（默认只读）`}
              onClick={() => onOpenMachine(sessionMeta.target_machine_code!)}
            >
              <Monitor className="size-3.5 text-emerald-600 dark:text-emerald-400" />
            </Button>
          )}
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label="全屏展开会话"
            title="全屏展开会话"
            onClick={() => {
              closeDock()
              if (sessionId) navigate(`/agent/${sessionId}`)
              else navigate('/agent')
            }}
          >
            <Maximize2 className="size-3.5" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label="收起伴随智测"
            title="收起伴随智测"
            onClick={closeDock}
          >
            <X className="size-4" />
          </Button>
        </div>
      </header>
    )
  }

  return (
    <header className="app-header justify-between border-b">
      <div className="flex min-w-0 flex-1 items-center gap-2.5">
        <SidebarTrigger aria-label="切换侧栏" />
        {mobileSessionsTrigger}
        <Separator orientation="vertical" className="self-center data-[orientation=vertical]:h-4" />
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <h1 className="truncate text-sm font-semibold">{sessionMeta?.title || '智测会话'}</h1>
            {sessionMeta?.target_machine_code && (
              <button
                type="button"
                data-testid="session-target-badge"
                onClick={() => onOpenMachine?.(sessionMeta.target_machine_code!)}
                title={
                  sessionMeta.target_work_dir
                    ? `目标机器：${sessionMeta.target_machine_code}\n工作目录：${sessionMeta.target_work_dir}\n点击在右侧分栏预览画面/终端（默认只读）`
                    : `目标机器：${sessionMeta.target_machine_code}\n点击在右侧分栏预览画面/终端（默认只读）`
                }
                className={cn(
                  'hidden h-6 max-w-64 shrink-0 cursor-pointer items-center gap-1 rounded-full border px-2 text-[11px] font-normal transition-colors sm:inline-flex',
                  activeMachineCode === sessionMeta.target_machine_code
                    ? 'border-primary/45 bg-primary/10 text-primary'
                    : 'border-border/80 bg-secondary/75 text-foreground/85 hover:border-primary/40 hover:bg-muted hover:text-foreground',
                )}
              >
                <Monitor className="size-3 shrink-0 text-emerald-600 dark:text-emerald-400" />
                <span className="truncate font-mono">{sessionMeta.target_machine_code}</span>
                {sessionMeta.target_work_dir && (
                  <>
                    <span className="text-muted-foreground/50">/</span>
                    <Folder className="size-3 shrink-0 text-muted-foreground" />
                    <span className="truncate">{workDirLabel(sessionMeta.target_work_dir)}</span>
                  </>
                )}
              </button>
            )}
            <span className="hidden truncate text-xs text-muted-foreground sm:inline">
              {agentName}
              {effectiveModelName ? ` · ${effectiveModelName}` : ''}
              {sessionMeta?.parent_session_id ? ' · 分叉自其他会话' : ''}
            </span>
          </div>
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-2">
        {archived && <Badge variant="secondary">已归档</Badge>}
        {sessionId && (
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="h-7 gap-1.5 px-2.5 text-xs"
            onClick={onOpenShare}
            data-testid="session-share-button"
          >
            <Share2 className="size-3.5" />
            <span>分享</span>
            {shareToken && <span className="size-1.5 rounded-full bg-emerald-500" title="当前已开启免登录分享" />}
          </Button>
        )}
        {sessionId && (
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="ghost" size="icon-sm" aria-label="会话操作">
                <MoreHorizontal className="size-4" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="w-44">
              <DropdownMenuItem onSelect={onOpenShare}>
                <Share2 className="size-3.5" />
                分享对话链接
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={onOpenRename}>
                <Pencil className="size-3.5" />
                重命名会话
              </DropdownMenuItem>
              <DropdownMenuItem disabled={running || compacting} onSelect={onCompact}>
                <Minimize2 className="size-3.5" />
                压缩上下文
              </DropdownMenuItem>
              <DropdownMenuItem disabled={running} onSelect={onFork}>
                <GitBranch className="size-3.5" />
                分叉当前会话
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuItem onSelect={onClone}>
                <Copy className="size-3.5" />
                克隆当前会话
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={onExport}>
                <Download className="size-3.5" />
                导出会话记录
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        )}
      </div>
    </header>
  )
}
