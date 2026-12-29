import { useEffect, useMemo, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import {
  AlertTriangle,
  ArrowUp,
  Check,
  ChevronDown,
  ChevronRight,
  Folder,
  FolderCheck,
  FolderCode,
  FolderX,
  Globe,
  HardDrive,
  LoaderCircle,
  Monitor,
  RefreshCw,
  Search,
} from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { api } from '@/lib/api'
import type { Machine } from '@/lib/types'
import { cn } from '@/lib/utils'
import type { WorkspaceSkillsSnapshot } from '../../types'
import { formatWorkspaceSkillStatus } from '../../workspace-skills'

function isOnlineSelectableMachine(m: Machine): boolean {
  return m.agent_status === 'online' && m.execution_status !== 'deleting'
}

export function workDirLabel(path?: string | null): string {
  const raw = (path || '').trim()
  if (!raw) return '工作目录'
  const normalized = raw.replace(/[\\/]+$/, '')
  if (!normalized) return raw
  const parts = normalized.split(/[\\/]/).filter(Boolean)
  return parts[parts.length - 1] || raw
}

function machineStatusLabel(m: Machine): string {
  switch (m.execution_status) {
    case 'running':
      return '执行中'
    case 'maintenance':
      return '维护中'
    case 'idle':
      return '空闲'
    default:
      return m.execution_status || '在线'
  }
}

export function ComposerTargetBar({
  targetMachineCode,
  targetWorkDir,
  disabled = false,
  workspaceSkills = null,
  refreshingWorkspaceSkills = false,
  onSelectTarget,
  onRefreshWorkspaceSkills,
  onOpenWorkspaceSkills,
}: {
  targetMachineCode: string | null
  targetWorkDir: string | null
  disabled?: boolean
  workspaceSkills?: WorkspaceSkillsSnapshot | null
  refreshingWorkspaceSkills?: boolean
  onSelectTarget: (next: { target_machine_code: string | null; target_work_dir: string | null }) => void
  onRefreshWorkspaceSkills?: () => void
  onOpenWorkspaceSkills?: () => void
}) {
  const [envOpen, setEnvOpen] = useState(false)
  const [dirOpen, setDirOpen] = useState(false)
  const [machineSearch, setMachineSearch] = useState('')
  const [browsePath, setBrowsePath] = useState('')
  const [pathInput, setPathInput] = useState('')

  const machinesQuery = useQuery({
    queryKey: ['ai-composer-machines'],
    queryFn: api.listMachines,
    enabled: envOpen || Boolean(targetMachineCode),
    staleTime: 5_000,
  })

  useEffect(() => {
    if (envOpen) {
      setMachineSearch('')
      void machinesQuery.refetch()
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [envOpen])

  const allMachines = machinesQuery.data || []
  const onlineMachines = useMemo(
    () =>
      allMachines
        .filter(isOnlineSelectableMachine)
        .sort((a, b) => (a.name || a.machine_code).localeCompare(b.name || b.machine_code)),
    [allMachines],
  )
  const filteredOnlineMachines = useMemo(() => {
    const q = machineSearch.trim().toLowerCase()
    if (!q) return onlineMachines
    return onlineMachines.filter((m) =>
      [m.machine_code, m.name, m.hostname, m.advertise_host, m.os_type]
        .filter(Boolean)
        .some((v) => String(v).toLowerCase().includes(q)),
    )
  }, [onlineMachines, machineSearch])

  const selectedMachine = useMemo(
    () => (targetMachineCode ? allMachines.find((m) => m.machine_code === targetMachineCode) ?? null : null),
    [allMachines, targetMachineCode],
  )
  const selectedMachineOffline = Boolean(
    targetMachineCode &&
      machinesQuery.isFetched &&
      (!selectedMachine || !isOnlineSelectableMachine(selectedMachine)),
  )

  useEffect(() => {
    if (!targetMachineCode) {
      setDirOpen(false)
    }
  }, [targetMachineCode])

  useEffect(() => {
    if (dirOpen && targetMachineCode) {
      const initial = targetWorkDir || ''
      setBrowsePath(initial)
      setPathInput(initial)
    }
  }, [dirOpen, targetMachineCode, targetWorkDir])

  const rootsQuery = useQuery({
    queryKey: ['ai-composer-machine-roots', targetMachineCode],
    queryFn: () => api.listMachineFileRoots(targetMachineCode!),
    enabled: dirOpen && Boolean(targetMachineCode) && !selectedMachineOffline,
    retry: false,
    staleTime: 15_000,
  })

  const filesQuery = useQuery({
    queryKey: ['ai-composer-machine-files', targetMachineCode, browsePath],
    queryFn: () => api.listMachineFiles(targetMachineCode!, browsePath || undefined),
    enabled: dirOpen && Boolean(targetMachineCode) && !selectedMachineOffline,
    retry: false,
  })

  const currentListedPath =
    filesQuery.data?.path && filesQuery.data.path !== '__computer__' ? filesQuery.data.path : ''

  useEffect(() => {
    if (dirOpen && currentListedPath && !browsePath) {
      setPathInput(currentListedPath)
    }
  }, [dirOpen, currentListedPath, browsePath])

  const subDirs = useMemo(
    () =>
      (filesQuery.data?.entries || [])
        .filter((e) => e.is_dir)
        .sort((a, b) => a.name.localeCompare(b.name)),
    [filesQuery.data?.entries],
  )

  const navigateDir = (nextPath: string) => {
    setBrowsePath(nextPath)
    setPathInput(nextPath === '__computer__' ? '' : nextPath)
  }

  const chooseWorkDir = (dir: string | null) => {
    const clean = dir?.trim() || null
    onSelectTarget({
      target_machine_code: targetMachineCode,
      target_work_dir: clean,
    })
    setDirOpen(false)
  }

  const envLabel = targetMachineCode
    ? selectedMachine?.name && selectedMachine.name !== targetMachineCode
      ? `${selectedMachine.name} (${targetMachineCode})`
      : targetMachineCode
    : 'TestX 平台'

  const dirDisabled = disabled || !targetMachineCode
  const hasTargetWorkDir = Boolean(targetMachineCode && targetWorkDir)
  const wsStatus = useMemo(
    () => formatWorkspaceSkillStatus(workspaceSkills, refreshingWorkspaceSkills, hasTargetWorkDir),
    [workspaceSkills, refreshingWorkspaceSkills, hasTargetWorkDir],
  )

  return (
    <div
      data-testid="composer-target-bar"
      className="flex flex-wrap items-center gap-1 px-1.5 pt-0.5 pb-1.5"
    >
      {/* 第一个选择器：TestX 平台（默认）或在线测试机 */}
      <Popover open={envOpen} onOpenChange={setEnvOpen}>
        <PopoverTrigger asChild>
          <button
            type="button"
            disabled={disabled}
            data-testid="target-env-trigger"
            title={
              targetMachineCode
                ? `目标测试机：${targetMachineCode}${selectedMachine?.advertise_host ? ` (${selectedMachine.advertise_host})` : ''}`
                : '默认在 TestX 平台上下文运行'
            }
            className={cn(
              'inline-flex h-7 max-w-[230px] cursor-pointer items-center gap-1.5 rounded-full px-2.5 text-[13px] font-normal transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50',
              envOpen
                ? 'bg-background text-foreground shadow-2xs ring-1 ring-border'
                : 'text-muted-foreground hover:bg-background/80 hover:text-foreground',
              targetMachineCode && !envOpen && 'text-foreground/90',
            )}
          >
            {targetMachineCode ? (
              <>
                <Monitor className="size-3.5 shrink-0" />
                <span
                  className={cn(
                    'size-1.5 shrink-0 rounded-full',
                    selectedMachineOffline ? 'bg-amber-500' : 'bg-emerald-500',
                  )}
                />
              </>
            ) : (
              <Globe className="size-3.5 shrink-0" />
            )}
            <span className="truncate">{envLabel}</span>
            <ChevronDown className="size-3 shrink-0 opacity-65" />
          </button>
        </PopoverTrigger>
        <PopoverContent
          side="top"
          align="start"
          sideOffset={8}
          data-testid="target-env-popover"
          className="w-80 rounded-2xl border p-1.5 shadow-lg"
        >
          {/* 平台默认选项 */}
          <button
            type="button"
            data-testid="target-env-platform"
            onClick={() => {
              onSelectTarget({ target_machine_code: null, target_work_dir: null })
              setEnvOpen(false)
            }}
            className={cn(
              'flex w-full cursor-pointer items-center gap-3 rounded-xl px-3 py-2.5 text-left transition-colors hover:bg-muted/70',
              !targetMachineCode && 'bg-muted/50',
            )}
          >
            <Globe className="size-4 shrink-0 text-foreground/80" />
            <div className="min-w-0 flex-1">
              <div className="text-[13.5px] font-medium text-foreground">TestX 平台</div>
              <div className="text-[12px] text-muted-foreground">默认 · 平台全局调度、分析与多机诊断</div>
            </div>
            {!targetMachineCode && <Check className="size-4 shrink-0 text-foreground" />}
          </button>

          <div className="my-1.5 border-t border-border/80" />

          {/* 在线测试机列表 */}
          <div className="px-2 pb-1.5">
            <div className="mb-1.5 flex items-center justify-between gap-2">
              <span className="text-[11.5px] font-medium text-muted-foreground">
                选择在线测试机（{onlineMachines.length} 台在线）
              </span>
              <button
                type="button"
                aria-label="刷新在线测试机"
                title="刷新在线测试机"
                onClick={() => void machinesQuery.refetch()}
                className="inline-flex size-5 cursor-pointer items-center justify-center rounded text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
              >
                <RefreshCw className={cn('size-3', machinesQuery.isFetching && 'animate-spin')} />
              </button>
            </div>
            <div className="relative">
              <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
              <Input
                value={machineSearch}
                onChange={(e) => setMachineSearch(e.target.value)}
                placeholder="搜索在线测试机…"
                className="h-7.5 pl-8 text-xs"
              />
            </div>
          </div>

          <div className="max-h-56 space-y-0.5 overflow-y-auto px-0.5">
            {machinesQuery.isLoading ? (
              <div className="flex items-center justify-center gap-1.5 py-6 text-xs text-muted-foreground">
                <LoaderCircle className="size-3.5 animate-spin" />
                正在加载在线测试机…
              </div>
            ) : filteredOnlineMachines.length === 0 ? (
              <div className="px-3 py-5 text-center text-xs text-muted-foreground">
                {onlineMachines.length === 0 ? '当前暂无在线测试机（仅支持选择在线机器）' : '未找到匹配的在线测试机'}
              </div>
            ) : (
              filteredOnlineMachines.map((m) => {
                const selected = targetMachineCode === m.machine_code
                const displayTitle =
                  m.name && m.name !== m.machine_code ? `${m.name} (${m.machine_code})` : m.machine_code
                const metaLine = [m.advertise_host || m.hostname, m.os_type, machineStatusLabel(m)]
                  .filter(Boolean)
                  .join(' · ')
                return (
                  <button
                    key={m.machine_code}
                    type="button"
                    data-testid="target-env-machine-option"
                    data-machine-code={m.machine_code}
                    onClick={() => {
                      const same = targetMachineCode === m.machine_code
                      onSelectTarget({
                        target_machine_code: m.machine_code,
                        target_work_dir: same ? targetWorkDir : null,
                      })
                      setEnvOpen(false)
                    }}
                    className={cn(
                      'flex w-full cursor-pointer items-center gap-2.5 rounded-xl px-2.5 py-2 text-left transition-colors hover:bg-muted/70',
                      selected && 'bg-muted/55',
                    )}
                  >
                    <div className="relative shrink-0">
                      <Monitor className="size-4 text-muted-foreground" />
                      <span className="absolute -right-0.5 -bottom-0.5 size-1.5 rounded-full bg-emerald-500 ring-1 ring-popover" />
                    </div>
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-[13px] font-medium text-foreground">{displayTitle}</div>
                      {metaLine && (
                        <div className="truncate text-[11.5px] text-muted-foreground">{metaLine}</div>
                      )}
                    </div>
                    {selected && <Check className="size-4 shrink-0 text-foreground" />}
                  </button>
                )
              })
            )}
          </div>
        </PopoverContent>
      </Popover>

      {/* 第二个选择器：机器工作目录（选择平台时禁用不可选） */}
      {dirDisabled ? (
        <button
          type="button"
          disabled
          data-testid="target-workdir-trigger"
          title="平台模式下不可选择工作目录，请先选择在线测试机"
          className="inline-flex h-7 max-w-[200px] cursor-not-allowed items-center gap-1.5 rounded-full px-2.5 text-[13px] font-normal text-muted-foreground/55 opacity-55"
        >
          <Folder className="size-3.5 shrink-0" />
          <span className="truncate">工作目录</span>
          <ChevronDown className="size-3 shrink-0 opacity-60" />
        </button>
      ) : (
        <Popover open={dirOpen} onOpenChange={setDirOpen}>
          <PopoverTrigger asChild>
            <button
              type="button"
              data-testid="target-workdir-trigger"
              title={targetWorkDir || '点击选择该测试机上的工作目录'}
              className={cn(
                'inline-flex h-7 max-w-[220px] cursor-pointer items-center gap-1.5 rounded-full px-2.5 text-[13px] font-normal transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
                dirOpen
                  ? 'bg-background text-foreground shadow-2xs ring-1 ring-border'
                  : 'text-muted-foreground hover:bg-background/80 hover:text-foreground',
                targetWorkDir && !dirOpen && 'text-foreground/90',
              )}
            >
              <Folder className="size-3.5 shrink-0" />
              <span className="truncate">{workDirLabel(targetWorkDir)}</span>
              <ChevronDown className="size-3 shrink-0 opacity-65" />
            </button>
          </PopoverTrigger>
          <PopoverContent
            side="top"
            align="start"
            sideOffset={8}
            data-testid="target-workdir-popover"
            className="w-88 rounded-2xl border p-1.5 shadow-lg"
          >
            {/* 路径栏 + 手动输入跳转 */}
            <div className="flex items-center gap-1 px-1 pb-1.5">
              <Button
                type="button"
                variant="outline"
                size="icon-sm"
                className="size-7 shrink-0"
                disabled={!filesQuery.data?.parent}
                title="返回上级目录"
                onClick={() => filesQuery.data?.parent && navigateDir(filesQuery.data.parent)}
              >
                <ArrowUp className="size-3.5" />
              </Button>
              <Input
                value={pathInput}
                onChange={(e) => setPathInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault()
                    navigateDir(pathInput.trim())
                  }
                }}
                placeholder="输入机器目录路径回车浏览"
                className="h-7 min-w-0 flex-1 font-mono text-[11.5px]"
              />
              <Button
                type="button"
                variant="secondary"
                size="sm"
                className="h-7 shrink-0 px-2 text-xs"
                disabled={!pathInput.trim() && !currentListedPath}
                title="将此路径设为工作目录"
                onClick={() => chooseWorkDir(pathInput.trim() || currentListedPath)}
              >
                选用
              </Button>
            </div>

            {/* 快捷盘符 / 工作区根目录 */}
            {rootsQuery.data && (
              <div className="mb-1.5 flex flex-wrap items-center gap-1 border-b border-border/70 px-1 pb-1.5">
                <button
                  type="button"
                  onClick={() => navigateDir('__computer__')}
                  className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border border-border/80 bg-muted/40 px-1.5 text-[11px] text-muted-foreground hover:bg-muted hover:text-foreground"
                >
                  <HardDrive className="size-3" />
                  此电脑
                </button>
                {rootsQuery.data.workspace_dir && (
                  <button
                    type="button"
                    title={rootsQuery.data.workspace_dir}
                    onClick={() => navigateDir(rootsQuery.data!.workspace_dir)}
                    className={cn(
                      'inline-flex h-6 cursor-pointer items-center rounded-md px-1.5 text-[11px] transition-colors',
                      currentListedPath === rootsQuery.data.workspace_dir
                        ? 'bg-muted font-medium text-foreground'
                        : 'text-muted-foreground hover:bg-muted/70 hover:text-foreground',
                    )}
                  >
                    工作区
                  </button>
                )}
                {(rootsQuery.data.shortcuts || []).slice(0, 4).map((sc) => (
                  <button
                    key={sc.path}
                    type="button"
                    title={sc.path}
                    onClick={() => navigateDir(sc.path)}
                    className={cn(
                      'inline-flex h-6 cursor-pointer items-center rounded-md px-1.5 text-[11px] transition-colors',
                      currentListedPath === sc.path
                        ? 'bg-muted font-medium text-foreground'
                        : 'text-muted-foreground hover:bg-muted/70 hover:text-foreground',
                    )}
                  >
                    {sc.name}
                  </button>
                ))}
                {(rootsQuery.data.roots || []).slice(0, 6).map((r) => (
                  <button
                    key={r.path}
                    type="button"
                    title={r.path}
                    onClick={() => navigateDir(r.path)}
                    className={cn(
                      'inline-flex h-6 cursor-pointer items-center rounded-md border border-border/60 px-1.5 font-mono text-[11px] transition-colors',
                      currentListedPath === r.path
                        ? 'bg-muted font-medium text-foreground'
                        : 'text-muted-foreground hover:bg-muted/70 hover:text-foreground',
                    )}
                  >
                    {r.name}
                  </button>
                ))}
              </div>
            )}

            {/* 目录列表：点击目录名直接选中，点击右侧箭头进入子目录 */}
            <div className="max-h-52 space-y-0.5 overflow-y-auto px-0.5">
              {selectedMachineOffline ? (
                <div className="px-3 py-4 text-center text-xs text-amber-600 dark:text-amber-400">
                  该测试机当前已离线，请先重新选择在线测试机
                </div>
              ) : filesQuery.isLoading ? (
                <div className="flex items-center justify-center gap-1.5 py-6 text-xs text-muted-foreground">
                  <LoaderCircle className="size-3.5 animate-spin" />
                  正在读取远程目录…
                </div>
              ) : filesQuery.isError ? (
                <div className="px-3 py-4 text-center text-xs text-muted-foreground">
                  无法浏览目录（{(filesQuery.error as Error)?.message || '请确认机器在线'}），可在上方手动输入路径后点「选用」
                </div>
              ) : subDirs.length === 0 ? (
                <div className="px-3 py-4 text-center text-xs text-muted-foreground">
                  当前目录下无子文件夹，可点击下方「使用当前目录」
                </div>
              ) : (
                subDirs.map((entry) => {
                  const selected = targetWorkDir === entry.path
                  return (
                    <div
                      key={entry.path}
                      className={cn(
                        'group/dir flex items-center rounded-xl transition-colors hover:bg-muted/70',
                        selected && 'bg-muted/55',
                      )}
                    >
                      <button
                        type="button"
                        data-testid="target-workdir-option"
                        onClick={() => chooseWorkDir(entry.path)}
                        title={`选用 ${entry.path}`}
                        className="flex min-w-0 flex-1 cursor-pointer items-center gap-2.5 px-2.5 py-1.5 text-left text-[13px] text-foreground/90"
                      >
                        <Folder className="size-4 shrink-0 text-muted-foreground" />
                        <span className="min-w-0 flex-1 truncate">{entry.name}</span>
                        {selected && <Check className="size-3.5 shrink-0 text-foreground" />}
                      </button>
                      <button
                        type="button"
                        aria-label={`进入 ${entry.name}`}
                        title="进入子目录"
                        onClick={() => navigateDir(entry.path)}
                        className="mr-1 inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-lg text-muted-foreground/70 transition-colors hover:bg-background hover:text-foreground"
                      >
                        <ChevronRight className="size-3.5" />
                      </button>
                    </div>
                  )
                })
              )}
            </div>

            {/* 底部操作：使用当前目录 / 不指定目录 */}
            <div className="mt-1.5 space-y-0.5 border-t border-border/80 pt-1.5">
              {currentListedPath && (
                <button
                  type="button"
                  onClick={() => chooseWorkDir(currentListedPath)}
                  title={currentListedPath}
                  className="flex w-full cursor-pointer items-center gap-2.5 rounded-xl px-2.5 py-1.5 text-left text-[12.5px] text-foreground/90 transition-colors hover:bg-muted/70"
                >
                  <FolderCheck className="size-4 shrink-0 text-muted-foreground" />
                  <span className="min-w-0 flex-1 truncate">
                    使用当前目录 <span className="font-mono text-[11.5px] text-muted-foreground">{currentListedPath}</span>
                  </span>
                </button>
              )}
              <button
                type="button"
                data-testid="target-workdir-clear"
                onClick={() => chooseWorkDir(null)}
                className="flex w-full cursor-pointer items-center gap-2.5 rounded-xl px-2.5 py-1.5 text-left text-[12.5px] text-muted-foreground transition-colors hover:bg-muted/70 hover:text-foreground"
              >
                <FolderX className="size-4 shrink-0" />
                <span className="min-w-0 flex-1">不指定工作目录（使用默认工作区）</span>
                {!targetWorkDir && <Check className="size-3.5 shrink-0 text-foreground" />}
              </button>
            </div>
          </PopoverContent>
        </Popover>
      )}

      {wsStatus.visible && !selectedMachineOffline && (
        <div
          data-testid="workspace-skills-status"
          className="ml-0.5 inline-flex items-center gap-0.5"
        >
          <button
            type="button"
            title={wsStatus.title}
            onClick={() => onOpenWorkspaceSkills?.()}
            className={cn(
              'inline-flex h-7 max-w-[200px] cursor-pointer items-center gap-1.5 rounded-full px-2.5 text-[12px] font-normal transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
              wsStatus.tone === 'ready' &&
                'bg-emerald-500/10 text-emerald-700 hover:bg-emerald-500/15 dark:text-emerald-300',
              wsStatus.tone === 'error' &&
                'bg-amber-500/10 text-amber-700 hover:bg-amber-500/15 dark:text-amber-300',
              wsStatus.tone === 'loading' && 'text-muted-foreground',
              wsStatus.tone === 'empty' &&
                'text-muted-foreground hover:bg-background/80 hover:text-foreground',
            )}
          >
            {wsStatus.tone === 'loading' ? (
              <LoaderCircle className="size-3 shrink-0 animate-spin" />
            ) : wsStatus.tone === 'error' ? (
              <AlertTriangle className="size-3 shrink-0" />
            ) : (
              <FolderCode className="size-3 shrink-0" />
            )}
            <span className="truncate">{wsStatus.label}</span>
          </button>
          {onRefreshWorkspaceSkills && (
            <button
              type="button"
              disabled={disabled || refreshingWorkspaceSkills}
              aria-label="刷新目录技能"
              title="重新扫描目标工作目录中的 skills"
              data-testid="refresh-workspace-skills-btn"
              onClick={() => onRefreshWorkspaceSkills()}
              className="inline-flex size-6 cursor-pointer items-center justify-center rounded-full text-muted-foreground transition-colors hover:bg-background/80 hover:text-foreground disabled:cursor-not-allowed disabled:opacity-50"
            >
              <RefreshCw className={cn('size-3', refreshingWorkspaceSkills && 'animate-spin')} />
            </button>
          )}
        </div>
      )}

      {selectedMachineOffline && (
        <span className="inline-flex items-center gap-1 px-1.5 text-[11.5px] text-amber-600 dark:text-amber-400">
          <AlertTriangle className="size-3 shrink-0" />
          <span>所选机器已离线，请重新选择在线机器</span>
        </span>
      )}
    </div>
  )
}
