import { useMemo, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { Eye, LayoutGrid, Monitor, Plus, Search, Terminal, X } from 'lucide-react'
import { api } from '@/lib/api'
import { useAuth } from '@/app/auth'
import { cn } from '@/lib/utils'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { StatusBadge } from '@/shared/status-badge'
import { useConsoleTabs, type ConsoleTabItem, type ConsoleTabStatus } from './console-tabs-context'
import {
  canOpenMachineConsole,
  isHCIManaged,
  machineDisplayName,
  machinePrimaryStatusKey,
} from './machine-utils'

function statusDotClass(status: ConsoleTabStatus): string {
  switch (status) {
    case 'ready':
      return 'bg-emerald-500'
    case 'waking':
      return 'bg-amber-500 animate-pulse'
    case 'error':
      return 'bg-rose-500'
    default:
      return 'bg-sky-500 animate-pulse'
  }
}

function shortShellTag(shell?: string): string {
  switch ((shell || '').toLowerCase()) {
    case 'powershell':
      return 'PS'
    case 'pwsh':
      return 'PWSH'
    case 'cmd':
      return 'CMD'
    case 'bash':
      return 'bash'
    case 'sh':
      return 'sh'
    default:
      return ''
  }
}

function renderTabTitle(tab: ConsoleTabItem): string {
  if (tab.kind === 'terminal' && tab.terminalIndex && tab.terminalIndex > 1) {
    return `${tab.label} #${tab.terminalIndex}`
  }
  return tab.label
}

export function ConsoleTabBar({ workspaceTitle }: { workspaceTitle: string }) {
  const { can } = useAuth()
  const { tabs, activeTabId, openTab, openTerminalTab, activateTab, closeTab, closeAllTabs } =
    useConsoleTabs()
  const [pickerOpen, setPickerOpen] = useState(false)
  const [keyword, setKeyword] = useState('')
  const canConsole = can('post/api/v1/machines/{machine_code}/console')
  const canTerminal =
    can('post/api/v1/machines/{machine_code}/terminal') ||
    can('post/api/v1/machines/{machine_code}/debug/commands')
  const canAddAny = canConsole || canTerminal

  const { data: machines = [], isLoading: loadingMachines } = useQuery({
    queryKey: ['machines'],
    queryFn: api.listMachines,
    enabled: pickerOpen && canAddAny,
  })

  const openDesktopSet = useMemo(
    () => new Set(tabs.filter((t) => t.kind === 'desktop').map((t) => t.machineCode)),
    [tabs],
  )
  const openTerminalCount = useMemo(() => {
    const map = new Map<string, number>()
    for (const t of tabs) {
      if (t.kind === 'terminal') {
        map.set(t.machineCode, (map.get(t.machineCode) || 0) + 1)
      }
    }
    return map
  }, [tabs])

  const filteredMachines = useMemo(() => {
    const q = keyword.trim().toLowerCase()
    const matched = machines.filter((m) => {
      if (!q) return true
      return (
        machineDisplayName(m).toLowerCase().includes(q) ||
        m.machine_code.toLowerCase().includes(q) ||
        (m.advertise_host || '').toLowerCase().includes(q)
      )
    })
    return matched.sort((a, b) => {
      const aOnline = a.agent_status === 'online' ? 1 : 0
      const bOnline = b.agent_status === 'online' ? 1 : 0
      if (aOnline !== bOnline) return bOnline - aOnline
      const aOk = canOpenMachineConsole(a) ? 1 : 0
      const bOk = canOpenMachineConsole(b) ? 1 : 0
      if (aOk !== bOk) return bOk - aOk
      return machineDisplayName(a).localeCompare(machineDisplayName(b))
    })
  }, [machines, keyword])

  if (tabs.length === 0) return null

  return (
    <div
      data-testid="console-tab-bar"
      role="tablist"
      aria-label="工作区与机器控制台/终端标签页"
      className="flex h-12 shrink-0 items-center gap-1 border-b border-sidebar-border bg-[var(--secondary-bg)] px-2.5 select-none"
    >
      {/* 固定工作区页签：随时切回当前业务页面，后台保持所有桌面与终端连接不断开 */}
      <button
        type="button"
        role="tab"
        aria-selected={activeTabId === null}
        data-testid="console-tab-workspace"
        data-active={activeTabId === null}
        onClick={() => activateTab(null)}
        className={cn(
          'flex h-8 shrink-0 items-center gap-1.5 rounded-md px-2.5 text-xs transition-colors',
          activeTabId === null
            ? 'bg-background font-medium text-foreground shadow-2xs ring-1 ring-border'
            : 'text-muted-foreground hover:bg-sidebar-accent/70 hover:text-foreground',
        )}
      >
        <LayoutGrid className="size-3.5 shrink-0" />
        <span className="max-w-32 truncate">{workspaceTitle}</span>
      </button>

      <span className="mx-0.5 h-4 w-px shrink-0 bg-border" />

      {/* 已打开的多台机器远程桌面 / 交互终端标签页 */}
      <div className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto py-1">
        {tabs.map((tab) => {
          const isActive = activeTabId === tab.id
          const isTerminal = tab.kind === 'terminal'
          const title = renderTabTitle(tab)
          const shellTag = isTerminal ? shortShellTag(tab.shell || tab.initialShell) : ''
          return (
            <div
              key={tab.id}
              role="tab"
              aria-selected={isActive}
              data-testid={
                isTerminal
                  ? `terminal-tab-${tab.machineCode}-${tab.terminalIndex ?? 1}`
                  : `console-tab-${tab.machineCode}`
              }
              data-tab-kind={tab.kind}
              data-active={isActive}
              onClick={() => activateTab(tab.id)}
              onAuxClick={(e) => {
                if (e.button === 1) {
                  e.preventDefault()
                  closeTab(tab.id)
                }
              }}
              title={`${isTerminal ? '交互终端' : '远程桌面'} · ${title}（${tab.machineCode}）· 中键可关闭`}
              className={cn(
                'group flex h-8 max-w-60 shrink-0 cursor-pointer items-center gap-1.5 rounded-md pl-2.5 pr-1 text-xs transition-colors',
                isActive
                  ? 'bg-zinc-900 font-medium text-zinc-100 shadow-2xs ring-1 ring-zinc-700/80 dark:bg-zinc-800'
                  : 'text-muted-foreground hover:bg-sidebar-accent/80 hover:text-foreground',
              )}
            >
              <span className={cn('size-1.5 shrink-0 rounded-full', statusDotClass(tab.status))} />
              {isTerminal ? (
                <Terminal className={cn('size-3 shrink-0', isActive ? 'text-emerald-400' : 'opacity-75')} />
              ) : (
                <Monitor className="size-3 shrink-0 opacity-75" />
              )}
              <span className="truncate">{title}</span>
              {shellTag && (
                <span
                  className={cn(
                    'shrink-0 rounded px-1 py-0.25 font-mono text-[10px] leading-none',
                    isActive
                      ? 'bg-zinc-800 text-zinc-300 ring-1 ring-zinc-700'
                      : 'bg-black/5 text-muted-foreground dark:bg-white/10',
                  )}
                >
                  {shellTag}
                </span>
              )}
              {!isTerminal && tab.readOnly && (
                <Eye
                  className={cn('size-3 shrink-0', isActive ? 'text-amber-300' : 'text-amber-500')}
                  aria-label="观摩只读"
                />
              )}
              <button
                type="button"
                data-testid={
                  isTerminal
                    ? `terminal-tab-close-${tab.machineCode}-${tab.terminalIndex ?? 1}`
                    : `console-tab-close-${tab.machineCode}`
                }
                aria-label={`关闭 ${title} ${isTerminal ? '终端' : '控制台'}`}
                onClick={(e) => {
                  e.stopPropagation()
                  closeTab(tab.id)
                }}
                className={cn(
                  'ml-0.5 flex size-4 shrink-0 items-center justify-center rounded transition-colors',
                  isActive
                    ? 'text-zinc-400 hover:bg-zinc-700 hover:text-white'
                    : 'text-muted-foreground/70 hover:bg-black/10 hover:text-foreground dark:hover:bg-white/10',
                )}
              >
                <X className="size-3" />
              </button>
            </div>
          )
        })}

        {/* 快捷添加更多机器远程桌面或交互终端 */}
        {canAddAny && (
          <Popover
            open={pickerOpen}
            onOpenChange={(next) => {
              setPickerOpen(next)
              if (!next) setKeyword('')
            }}
          >
            <PopoverTrigger asChild>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                data-testid="console-tab-add-btn"
                aria-label="打开新机器控制台或终端"
                title="新增远程桌面或交互终端标签页"
                className="size-8 shrink-0 rounded-md text-muted-foreground hover:bg-sidebar-accent hover:text-foreground"
              >
                <Plus className="size-3.5" />
              </Button>
            </PopoverTrigger>
            <PopoverContent align="start" sideOffset={6} className="w-96 p-2">
              <div className="space-y-2">
                <div className="relative">
                  <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
                  <Input
                    value={keyword}
                    onChange={(e) => setKeyword(e.target.value)}
                    placeholder="选择机器打开远程桌面或交互终端…"
                    className="h-8 pl-8 text-xs"
                    autoFocus
                  />
                </div>
                <div className="max-h-72 space-y-1 overflow-y-auto">
                  {loadingMachines ? (
                    <div className="py-6 text-center text-xs text-muted-foreground">正在加载机器列表…</div>
                  ) : filteredMachines.length === 0 ? (
                    <div className="py-6 text-center text-xs text-muted-foreground">未找到匹配的测试机</div>
                  ) : (
                    filteredMachines.map((m) => {
                      const desktopOk = canConsole && canOpenMachineConsole(m)
                      const terminalOk = canTerminal && m.agent_status === 'online'
                      const desktopOpen = openDesktopSet.has(m.machine_code)
                      const termCount = openTerminalCount.get(m.machine_code) || 0
                      const label = machineDisplayName(m)
                      return (
                        <div
                          key={m.machine_code}
                          className="flex items-center justify-between gap-2 rounded-md px-2 py-1.5 text-xs hover:bg-accent/60"
                        >
                          <div className="min-w-0 flex-1">
                            <div className="flex items-center gap-1.5">
                              <span className="truncate font-medium text-foreground">{label}</span>
                              <StatusBadge value={machinePrimaryStatusKey(m)} />
                            </div>
                            <div className="mt-0.5 truncate font-mono text-[10px] text-muted-foreground">
                              {m.advertise_host || m.machine_code}
                              {isHCIManaged(m) ? ' · 超融合' : m.agent_status === 'online' ? ' · PZAgent' : ' · 离线'}
                              {termCount > 0 ? ` · 已开 ${termCount} 个终端` : ''}
                            </div>
                          </div>

                          <div className="flex shrink-0 items-center gap-1">
                            {canTerminal && (
                              <Button
                                type="button"
                                size="sm"
                                variant="outline"
                                data-testid={`picker-open-terminal-${m.machine_code}`}
                                disabled={!terminalOk}
                                onClick={() => {
                                  openTerminalTab({
                                    machineCode: m.machine_code,
                                    label,
                                    osType: m.os_type,
                                    forceNew: true,
                                  })
                                  setPickerOpen(false)
                                  setKeyword('')
                                }}
                                className="h-7 gap-1 px-2 text-[11px]"
                                title={terminalOk ? '新开交互式远程终端标签页' : 'PZAgent 离线，无法打开终端'}
                              >
                                <Terminal className="size-3 text-emerald-600 dark:text-emerald-400" />
                                终端
                              </Button>
                            )}
                            {canConsole && (
                              <Button
                                type="button"
                                size="sm"
                                variant={desktopOpen ? 'secondary' : 'outline'}
                                data-testid={`picker-open-desktop-${m.machine_code}`}
                                disabled={!desktopOk}
                                onClick={() => {
                                  openTab({ machineCode: m.machine_code, label })
                                  setPickerOpen(false)
                                  setKeyword('')
                                }}
                                className="h-7 gap-1 px-2 text-[11px]"
                                title={desktopOk ? '打开远程桌面标签页' : '当前不可打开远程桌面'}
                              >
                                <Monitor className="size-3" />
                                桌面
                                {desktopOpen && (
                                  <Badge variant="outline" className="ml-0.5 h-3.5 px-1 text-[9px]">
                                    已开
                                  </Badge>
                                )}
                              </Button>
                            )}
                          </div>
                        </div>
                      )
                    })
                  )}
                </div>
              </div>
            </PopoverContent>
          </Popover>
        )}
      </div>

      {tabs.length >= 2 && (
        <Button
          type="button"
          variant="ghost"
          size="sm"
          data-testid="console-tab-close-all"
          onClick={closeAllTabs}
          className="h-8 shrink-0 px-2 text-xs text-muted-foreground hover:text-foreground"
        >
          全部关闭
        </Button>
      )}
    </div>
  )
}
