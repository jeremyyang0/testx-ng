import { useState, type ReactNode, type RefObject } from 'react'
import { useNavigate } from 'react-router-dom'
import { useQueryClient } from '@tanstack/react-query'
import {
  AtSign,
  BookOpen,
  Check,
  ChevronDown,
  ChevronRight,
  Gauge,
  LoaderCircle,
  Minimize2,
  Paperclip,
  Plug,
  Plus,
  Puzzle,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Terminal,
} from 'lucide-react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuPortal,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { cn } from '@/lib/utils'
import {
  PERMISSION_MODE_META,
  THINKING_LEVEL_META,
  formatThinkingShort,
  normalizeDefaultThinkingLevel,
  normalizeThinkingLevels,
  resolveThinkingForModel,
  type ThinkingLevelKey,
} from '../../thinking'
import type { AiModelRecord, ContextUsageSummary, PermissionMode } from '../../types'
import type { MentionCategory } from '../context-mention-picker'
import { COMPOSER_TOOL, formatCompactTokens, providerAccent } from './render-blocks'

function ContextRing({ percent, className }: { percent: number; className?: string }) {
  const clamped = Math.max(0, Math.min(100, percent))
  const r = 5
  const c = 2 * Math.PI * r
  const offset = c * (1 - clamped / 100)
  return (
    <svg viewBox="0 0 14 14" className={cn('size-3.5 shrink-0 -rotate-90', className)} aria-hidden="true">
      <circle cx="7" cy="7" r={r} fill="none" stroke="currentColor" strokeOpacity="0.2" strokeWidth="1.6" />
      <circle
        cx="7"
        cy="7"
        r={r}
        fill="none"
        stroke="currentColor"
        strokeWidth="1.6"
        strokeLinecap="round"
        strokeDasharray={c}
        strokeDashoffset={offset}
      />
    </svg>
  )
}

export function ComposerToolbar({
  isDock,
  sessionId,
  archived,
  running,
  uploading,
  compacting,
  pendingAttachmentCount,
  contextMentionCount,
  kbScopeCount,
  activeMcpCount,
  activeSkillCount,
  contextUsage,
  liveContextTokens,
  permissionMode,
  models,
  effectiveModelId,
  effectiveModel,
  effectiveModelName,
  effectiveThinking,
  thinkingLevel,
  fileInputRef,
  onOpenScopePicker,
  onTriggerSlash,
  onOpenEnvironment,
  onCompact,
  onPatchConfig,
  onRefreshBootstrap,
  trailingActions,
}: {
  isDock: boolean
  sessionId: string | null
  archived: boolean
  running: boolean
  uploading: boolean
  compacting: boolean
  pendingAttachmentCount: number
  contextMentionCount: number
  kbScopeCount: number
  activeMcpCount: number
  activeSkillCount: number
  contextUsage?: ContextUsageSummary
  liveContextTokens: number | null
  permissionMode: PermissionMode
  models: AiModelRecord[]
  effectiveModelId: string
  effectiveModel: AiModelRecord | null
  effectiveModelName: string
  effectiveThinking: ThinkingLevelKey
  thinkingLevel: string
  fileInputRef: RefObject<HTMLInputElement | null>
  onOpenScopePicker: (category: MentionCategory) => void
  onTriggerSlash: () => void
  onOpenEnvironment: (tab: 'skills' | 'mcp') => void
  onCompact: () => void
  onPatchConfig: (patch: {
    model_id?: string
    thinking_level?: string
    permission_mode?: PermissionMode
  }) => Promise<void>
  onRefreshBootstrap?: () => void
  trailingActions?: ReactNode
}) {
  const navigate = useNavigate()
  const qc = useQueryClient()
  const [addMenuOpen, setAddMenuOpen] = useState(false)
  const [modelPickerOpen, setModelPickerOpen] = useState(false)

  const ctxWindow = effectiveModel?.context_window || contextUsage?.context_window || 0
  const usedTokens = liveContextTokens ?? contextUsage?.used_tokens ?? 0
  const showContextUsage = Boolean(sessionId) && ctxWindow > 0 && usedTokens > 0
  const ctxPercent = showContextUsage ? Math.min(100, Math.round((usedTokens / ctxWindow) * 1000) / 10) : 0
  const ctxThreshold = contextUsage?.compaction_threshold || Math.max(0, Math.round(ctxWindow * 0.78))
  const isDanger = ctxPercent >= 78
  const isWarning = !isDanger && ctxPercent >= 60

  return (
    <div
      className={cn('flex min-w-0 items-center pb-2', isDock ? 'gap-1 px-2' : 'gap-1.5 px-2.5')}
      data-testid="workspace-toolbar"
    >
      <DropdownMenu open={addMenuOpen} onOpenChange={setAddMenuOpen}>
        <DropdownMenuTrigger asChild>
          <button
            type="button"
            aria-label="添加上下文与工具"
            title="添加上下文、上传附件或配置 MCP / Skills"
            disabled={archived}
            data-testid="composer-add-menu-trigger"
            className={cn(
              'ws-press relative flex size-7 shrink-0 items-center justify-center rounded-full bg-muted/80 text-foreground/80 transition-colors hover:bg-muted hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-50',
              addMenuOpen && 'bg-muted text-foreground',
            )}
          >
            {uploading ? (
              <LoaderCircle className="size-3.5 animate-spin" />
            ) : (
              <Plus className={cn('size-4 transition-transform duration-150', addMenuOpen && 'rotate-45')} />
            )}
          </button>
        </DropdownMenuTrigger>
        <DropdownMenuContent
          side="top"
          align="start"
          sideOffset={10}
          onCloseAutoFocus={(e) => e.preventDefault()}
          className="w-60 rounded-2xl p-1.5 shadow-xl"
          data-testid="composer-add-menu"
        >
          <DropdownMenuLabel className="px-2.5 py-1.5 text-xs font-medium text-muted-foreground">
            添加上下文
          </DropdownMenuLabel>

          <DropdownMenuItem
            disabled={archived || uploading}
            data-testid="composer-add-upload"
            className="flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13px]"
            onSelect={() => {
              requestAnimationFrame(() => fileInputRef.current?.click())
            }}
          >
            <Paperclip className="size-4 shrink-0 text-foreground/75" />
            <span className="flex-1">上传文件</span>
            <span className="text-[11px] text-muted-foreground">
              {pendingAttachmentCount > 0 ? `已选 ${pendingAttachmentCount}` : '拖拽/粘贴'}
            </span>
          </DropdownMenuItem>

          <DropdownMenuItem
            disabled={archived}
            data-testid="composer-add-mentions"
            className="flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13px]"
            onSelect={() => onOpenScopePicker('project')}
          >
            <AtSign className="size-4 shrink-0 text-foreground/75" />
            <span className="flex-1">引用平台对象</span>
            <span
              className={cn(
                'text-[11px]',
                contextMentionCount > 0 ? 'font-medium text-primary' : 'text-muted-foreground',
              )}
            >
              {contextMentionCount > 0 ? `已选 ${contextMentionCount}` : '项目/任务/机器'}
            </span>
          </DropdownMenuItem>

          <DropdownMenuItem
            disabled={archived}
            data-testid="composer-add-kb"
            className="flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13px]"
            onSelect={() => onOpenScopePicker('knowledge')}
          >
            <BookOpen className="size-4 shrink-0 text-foreground/75" />
            <span className="flex-1">知识库</span>
            <span
              className={cn(
                'text-[11px]',
                kbScopeCount > 0 ? 'font-medium text-primary' : 'text-muted-foreground',
              )}
            >
              {kbScopeCount > 0 ? `已选 ${kbScopeCount}` : '空间/文档'}
            </span>
          </DropdownMenuItem>

          <DropdownMenuItem
            disabled={running || archived}
            data-testid="composer-add-slash"
            className="flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13px]"
            onSelect={onTriggerSlash}
          >
            <Terminal className="size-4 shrink-0 text-foreground/75" />
            <span className="flex-1">快捷命令</span>
            <span className="font-mono text-[11px] text-muted-foreground">/</span>
          </DropdownMenuItem>

          <DropdownMenuSeparator className="my-1.5" />

          <DropdownMenuItem
            data-testid="composer-add-mcp"
            className="flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13px]"
            onSelect={() => {
              requestAnimationFrame(() => onOpenEnvironment('mcp'))
            }}
          >
            <Plug className="size-4 shrink-0 text-foreground/75" />
            <span className="flex-1">MCP 工具</span>
            {activeMcpCount > 0 ? (
              <span className="font-mono text-[11px] tabular-nums text-muted-foreground">已启用 {activeMcpCount}</span>
            ) : (
              <span className="text-xs font-medium text-primary">去配置</span>
            )}
          </DropdownMenuItem>

          <DropdownMenuItem
            data-testid="composer-add-skills"
            className="flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13px]"
            onSelect={() => {
              requestAnimationFrame(() => onOpenEnvironment('skills'))
            }}
          >
            <Puzzle className="size-4 shrink-0 text-foreground/75" />
            <span className="flex-1">业务技能</span>
            {activeSkillCount > 0 ? (
              <span className="font-mono text-[11px] tabular-nums text-muted-foreground">
                已启用 {activeSkillCount}
              </span>
            ) : (
              <span className="text-xs font-medium text-primary">去配置</span>
            )}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>

      <div className="min-w-1 flex-1" />

      {showContextUsage && (
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              type="button"
              variant="outline"
              size="xs"
              aria-label="查看上下文窗口占用"
              data-testid="context-usage-trigger"
              className={cn(
                COMPOSER_TOOL,
                'shrink-0 font-mono tabular-nums',
                isDock ? 'gap-1 px-1.5' : 'gap-1.5',
                isDanger &&
                  'border-red-500/30 bg-red-500/10 text-red-700 hover:bg-red-500/15 hover:text-red-800 dark:text-red-400 dark:hover:text-red-300',
                isWarning &&
                  'border-amber-500/30 bg-amber-500/10 text-amber-800 hover:bg-amber-500/15 hover:text-amber-900 dark:text-amber-300 dark:hover:text-amber-200',
              )}
            >
              <ContextRing percent={ctxPercent} />
              <span>
                {isDock
                  ? `${Math.round(ctxPercent)}%`
                  : `${formatCompactTokens(usedTokens)} / ${formatCompactTokens(ctxWindow)}`}
              </span>
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent
            side="top"
            align="end"
            className="w-64 rounded-xl p-2"
            data-testid="context-usage-menu"
          >
            <div className="space-y-2 px-1.5 py-1">
              <div className="flex items-center justify-between text-xs">
                <span className="font-medium text-foreground">上下文窗口</span>
                <span className="font-mono tabular-nums text-muted-foreground">{ctxPercent.toFixed(1)}%</span>
              </div>
              <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
                <div
                  className={cn(
                    'h-full rounded-full transition-all',
                    isDanger ? 'bg-red-500' : isWarning ? 'bg-amber-500' : 'bg-foreground/70',
                  )}
                  style={{ width: `${Math.max(2, Math.min(100, ctxPercent))}%` }}
                />
              </div>
              <div className="space-y-1 text-[11px] text-muted-foreground">
                <div className="flex items-center justify-between font-mono tabular-nums">
                  <span>当前活跃</span>
                  <span className="text-foreground">
                    {usedTokens.toLocaleString()} / {ctxWindow.toLocaleString()}
                  </span>
                </div>
                <div className="flex items-center justify-between font-mono tabular-nums">
                  <span>自动压缩线</span>
                  <span>约 {ctxThreshold.toLocaleString()}</span>
                </div>
              </div>
            </div>
            <DropdownMenuSeparator className="my-1.5" />
            <DropdownMenuItem
              disabled={running || compacting || archived}
              className="flex items-center gap-2 rounded-lg px-2 py-1.5 text-xs"
              onSelect={onCompact}
            >
              <Minimize2 className="size-3.5 shrink-0" />
              <span>{compacting ? '正在压缩上下文…' : '立即压缩上下文 (/compact)'}</span>
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      )}

      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            type="button"
            variant="outline"
            size="xs"
            disabled={running || archived}
            aria-label="切换 Agent 权限模式"
            title={PERMISSION_MODE_META[permissionMode].label}
            data-testid="permission-mode-trigger"
            className={cn(
              COMPOSER_TOOL,
              'shrink-0',
              isDock && 'gap-1 px-1.5',
              permissionMode === 'bypass' &&
                'bg-amber-500/12 font-medium text-amber-800 hover:bg-amber-500/20 hover:text-amber-900 dark:bg-amber-500/18 dark:text-amber-300 dark:hover:bg-amber-500/25',
            )}
          >
            {permissionMode === 'bypass' ? (
              <ShieldAlert className="size-3 shrink-0 text-amber-600 dark:text-amber-400" strokeWidth={1.85} />
            ) : (
              <ShieldCheck className="size-3 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={1.85} />
            )}
            <span>
              {isDock
                ? permissionMode === 'bypass'
                  ? 'Bypass'
                  : '审批'
                : PERMISSION_MODE_META[permissionMode].label}
            </span>
            <ChevronDown className="size-3 opacity-60" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent side="top" align="end" className="w-44 rounded-xl p-1" data-testid="permission-mode-menu">
          {(['request_review', 'bypass'] as PermissionMode[]).map((mode) => {
            const meta = PERMISSION_MODE_META[mode]
            const active = permissionMode === mode
            return (
              <DropdownMenuItem
                key={mode}
                title={meta.description}
                className={cn(
                  'flex items-center gap-2 rounded-lg px-2.5 py-1.5 text-xs',
                  active && 'bg-accent/70',
                )}
                onSelect={() => {
                  if (mode === permissionMode) return
                  void onPatchConfig({ permission_mode: mode })
                  if (mode === 'bypass') {
                    toast.warning('已切换为 Bypass 模式：写操作与测试机命令将免审批直接执行')
                  } else {
                    toast.success('已切换为 Request Review 模式：写操作将弹出审批卡片')
                  }
                }}
              >
                {mode === 'bypass' ? (
                  <ShieldAlert className="size-3 shrink-0 text-amber-600 dark:text-amber-400" strokeWidth={1.85} />
                ) : (
                  <ShieldCheck className="size-3 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={1.85} />
                )}
                <span className="flex-1 truncate font-medium text-foreground">{meta.label}</span>
                {active && <Check className="size-3.5 shrink-0 text-primary" />}
              </DropdownMenuItem>
            )
          })}
        </DropdownMenuContent>
      </DropdownMenu>

      <DropdownMenu open={modelPickerOpen} onOpenChange={setModelPickerOpen}>
        <DropdownMenuTrigger asChild>
          <Button
            type="button"
            variant="outline"
            size="xs"
            disabled={running || archived}
            aria-label="切换模型与思考强度"
            title={
              effectiveModel?.supports_reasoning !== false
                ? `${effectiveModelName} · ${formatThinkingShort(effectiveThinking)}`
                : effectiveModelName
            }
            data-testid="unified-model-thinking-trigger"
            className={cn(
              COMPOSER_TOOL,
              'min-w-0 shrink overflow-hidden',
              isDock ? 'gap-1 px-1.5' : 'gap-1.5',
            )}
          >
            <Sparkles className={cn('size-3.5 shrink-0', providerAccent(effectiveModel?.provider))} />
            <span className={cn('min-w-0 truncate font-medium text-foreground', isDock ? 'max-w-28' : 'max-w-36')}>
              {effectiveModelName}
            </span>
            {!isDock && effectiveModel?.supports_reasoning !== false && (
              <span className="shrink-0 text-muted-foreground">{formatThinkingShort(effectiveThinking)}</span>
            )}
            <ChevronDown className="size-3 shrink-0 opacity-60" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent
          side="top"
          align="end"
          className="w-72 rounded-xl p-1.5"
          data-testid="unified-model-thinking-menu"
        >
          <div className="flex items-center justify-between px-2.5 py-1.5">
            <span className="text-xs font-medium text-muted-foreground">模型</span>
            <button
              type="button"
              aria-label="刷新模型列表"
              title="刷新模型列表"
              onClick={(e) => {
                e.preventDefault()
                e.stopPropagation()
                onRefreshBootstrap?.()
                void qc.invalidateQueries({ queryKey: ['ai-bootstrap'] })
              }}
              className="rounded p-1 text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
            >
              <RefreshCw className="size-3.5" />
            </button>
          </div>

          {models.length === 0 && (
            <DropdownMenuItem
              className="px-2.5 py-2 text-xs text-muted-foreground"
              onSelect={() => navigate('/system/ai-config')}
            >
              尚未配置对话模型，前往配置…
            </DropdownMenuItem>
          )}

          {models.map((m) => {
            const activeModel = m.id === effectiveModelId
            const allowedLevels = normalizeThinkingLevels(m.thinking_levels, m.supports_reasoning)
            const modelDefaultThinking = normalizeDefaultThinkingLevel(
              m.default_thinking_level,
              allowedLevels,
              m.supports_reasoning,
            )
            const shownThinking = activeModel ? effectiveThinking : modelDefaultThinking
            const hasThinkingSubmenu = m.supports_reasoning && allowedLevels.length > 1

            if (!hasThinkingSubmenu) {
              const soleLevel = allowedLevels[0] ?? 'off'
              return (
                <DropdownMenuItem
                  key={m.id}
                  className={cn('flex items-center gap-2 rounded-lg px-2.5 py-2 text-xs', activeModel && 'bg-accent/70')}
                  onSelect={() => void onPatchConfig({ model_id: m.id, thinking_level: soleLevel })}
                >
                  <Sparkles className={cn('size-3.5 shrink-0', providerAccent(m.provider))} />
                  <span className="truncate font-medium text-foreground">{m.name}</span>
                  {m.supports_reasoning && (
                    <span className="shrink-0 text-muted-foreground">{formatThinkingShort(soleLevel)}</span>
                  )}
                  {m.is_default && (
                    <Badge variant="secondary" className="h-4 shrink-0 px-1 text-[10px] font-normal">
                      默认
                    </Badge>
                  )}
                  {activeModel && <Check className="ml-auto size-3.5 shrink-0 text-primary" />}
                </DropdownMenuItem>
              )
            }

            return (
              <DropdownMenuSub key={m.id}>
                <DropdownMenuSubTrigger
                  className={cn('flex items-center gap-2 rounded-lg px-2.5 py-2 text-xs', activeModel && 'bg-accent/70')}
                  onClick={(e) => {
                    e.preventDefault()
                    const nextThinking = activeModel
                      ? effectiveThinking
                      : resolveThinkingForModel(thinkingLevel, m)
                    void onPatchConfig({ model_id: m.id, thinking_level: nextThinking })
                    setModelPickerOpen(false)
                  }}
                >
                  <Sparkles className={cn('size-3.5 shrink-0', providerAccent(m.provider))} />
                  <span className="min-w-0 truncate font-medium text-foreground">{m.name}</span>
                  <span className="shrink-0 text-muted-foreground">{formatThinkingShort(shownThinking)}</span>
                  {m.is_default && (
                    <Badge variant="secondary" className="h-4 shrink-0 px-1 text-[10px] font-normal">
                      默认
                    </Badge>
                  )}
                </DropdownMenuSubTrigger>
                <DropdownMenuPortal>
                  <DropdownMenuSubContent
                    sideOffset={6}
                    className="w-48 rounded-xl p-1.5"
                    data-testid={`thinking-submenu-${m.id}`}
                  >
                    <DropdownMenuLabel className="px-2.5 py-1 text-[11px] font-medium text-muted-foreground">
                      思考强度
                    </DropdownMenuLabel>
                    {allowedLevels.map((lvl) => {
                      const meta = THINKING_LEVEL_META[lvl]
                      const selected = activeModel && effectiveThinking === lvl
                      return (
                        <DropdownMenuItem
                          key={lvl}
                          className={cn(
                            'flex items-center justify-between gap-2 rounded-lg px-2.5 py-1.5 text-xs',
                            selected && 'bg-accent/70',
                          )}
                          onSelect={() => {
                            void onPatchConfig({ model_id: m.id, thinking_level: lvl })
                            setModelPickerOpen(false)
                          }}
                        >
                          <div className="flex min-w-0 items-center gap-1.5">
                            <span className="font-medium text-foreground">{meta.compactLabel}</span>
                            <span className="text-[11px] text-muted-foreground">{meta.label}</span>
                          </div>
                          {selected && <Check className="size-3.5 shrink-0 text-primary" />}
                        </DropdownMenuItem>
                      )
                    })}
                  </DropdownMenuSubContent>
                </DropdownMenuPortal>
              </DropdownMenuSub>
            )
          })}

          <DropdownMenuSeparator className="my-1.5" />
          <DropdownMenuItem
            className="flex items-center gap-2 rounded-lg px-2.5 py-2 text-xs text-muted-foreground hover:text-foreground"
            onSelect={() => navigate('/system/ai-config')}
          >
            <Gauge className="size-3.5 shrink-0" />
            <span>模型与思考配置</span>
            <ChevronRight className="ml-auto size-3.5 opacity-60" />
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>

      {trailingActions}
    </div>
  )
}
