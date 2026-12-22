import {
  ArrowUpCircle,
  FolderOpen,
  MonitorCheck,
  MonitorOff,
  MonitorPlay,
  Power,
  PowerOff,
  Settings2,
  Star,
  Terminal,
  Trash2,
  Wrench,
} from 'lucide-react'
import type { Machine } from '@/lib/types'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Checkbox } from '@/components/ui/checkbox'
import { StatusBadge } from '@/shared/status-badge'
import { useConsoleTabs } from './console-tabs-context'
import { MachineSystem } from './system-icon'
import { ResourceSparklines } from './resource-sparkline'
import {
  HCI_POWER_POLICY_LABELS,
  canOpenMachineConsole,
  isHCIManaged,
  isManagedStopped,
  machineDisplayName,
  machinePrimaryStatusKey,
} from './machine-utils'

export type CardDensity = 'standard' | 'compact'

export interface MachineCardActions {
  selected: boolean
  onToggleSelect: () => void
  onToggleFavorite: () => void
  onOpenDetail: () => void
  onToggleMaint: () => void
  onOpenDebug: () => void
  onOpenFiles: () => void
  onOpenUpdate: () => void
  onPowerOn: () => void
  onPowerOff: () => void
  onDelete: () => void
  perms: {
    maint: boolean
    debug: boolean
    files: boolean
    update: boolean
    powerOn: boolean
    powerOff: boolean
    console: boolean
    del: boolean
    canFavorite: boolean
  }
}

export function MachineCard({
  machine: m,
  density,
  projectNames,
  actions,
}: {
  machine: Machine
  density: CardDensity
  projectNames: string[]
  actions: MachineCardActions
}) {
  const { openTab } = useConsoleTabs()
  const online = m.agent_status === 'online'
  const inMaint = m.execution_status === 'maintenance'
  const deleting = m.execution_status === 'deleting'
  const managed = isHCIManaged(m)
  const canConsole = !deleting && canOpenMachineConsole(m)
  const stopped = isManagedStopped(m)
  const primaryStatus = machinePrimaryStatusKey(m)

  return (
    <Card className={`transition-colors ${actions.selected ? 'border-primary ring-1 ring-primary/30' : ''}`}>
      <CardContent className={density === 'compact' ? 'space-y-2.5 p-3.5' : 'space-y-3 p-4'}>
        {/* 顶行：勾选 + 名称 + 收藏 */}
        <div className="flex items-start justify-between gap-2">
          <div className="flex min-w-0 items-start gap-2">
            <Checkbox checked={actions.selected} onCheckedChange={actions.onToggleSelect} className="mt-0.5" />
            <div className="min-w-0">
              <button
                type="button"
                onClick={actions.onOpenDetail}
                className="block max-w-full truncate text-left text-sm font-semibold hover:text-primary hover:underline"
              >
                {machineDisplayName(m)}
              </button>
              <div className="flex flex-wrap items-center gap-1.5 font-mono text-[11px] text-muted-foreground">
                <span className="truncate">
                  {m.advertise_host}:{m.api_port} · v{m.agent_version || '0.1.0'}
                </span>
                {m.agent_update_status === 'update_available' && m.latest_agent_version && (
                  <Badge
                    variant="outline"
                    className="border-amber-500/50 bg-amber-500/10 px-1.5 py-0 font-mono text-[10px] text-amber-700 dark:text-amber-300"
                  >
                    可更新 v{m.latest_agent_version}
                  </Badge>
                )}
              </div>
            </div>
          </div>
          {actions.perms.canFavorite && (
            <button
              type="button"
              onClick={actions.onToggleFavorite}
              className="rounded p-1 text-muted-foreground hover:text-amber-500"
              title={m.is_favorite ? '取消收藏' : '加入收藏'}
            >
              <Star className={`size-4 ${m.is_favorite ? 'fill-amber-400 text-amber-500' : ''}`} />
            </button>
          )}
        </div>

        {/* 状态徽章行 */}
        <div className="flex flex-wrap items-center gap-1.5">
          <StatusBadge value={primaryStatus} />
          <MachineSystem machine={m} badge />
          {online &&
            (m.screen_available ? (
              <Badge variant="outline" className="gap-1 px-1.5 text-[11px] text-emerald-700 dark:text-emerald-300">
                <MonitorCheck className="size-3" /> 有桌面
              </Badge>
            ) : (
              <Badge variant="outline" className="gap-1 px-1.5 text-[11px] text-amber-700 dark:text-amber-300">
                <MonitorOff className="size-3" /> 无桌面
              </Badge>
            ))}
          {managed && (
            <Badge variant="secondary" className="px-1.5 text-[11px]">
              {HCI_POWER_POLICY_LABELS[m.hci_power_policy || 'elastic'] || m.hci_power_policy}
              {m.hci_vcpu ? ` · ${m.hci_vcpu}c` : ''}
            </Badge>
          )}
        </div>

        {/* 资源趋势（标准卡片显示 10 点 Sparkline） */}
        {density === 'standard' && (
          <div className="rounded-md border bg-muted/20 px-2.5 py-2">
            {online ? (
              <ResourceSparklines resources={m.resources} history={m.resource_history} />
            ) : (
              <div className="py-2 text-center text-xs text-muted-foreground">
                {stopped ? '已关机节能待唤醒（有任务时自动拉起）' : 'Agent 离线，暂无实时遥测'}
              </div>
            )}
          </div>
        )}

        {/* 项目标签与异常提示 */}
        {density === 'standard' && (
          <div className="flex flex-wrap gap-1">
            {projectNames.length > 0 ? (
              <>
                {projectNames.slice(0, 3).map((pn) => (
                  <Badge key={pn} variant="outline" className="max-w-[120px] truncate text-[10px]">
                    {pn}
                  </Badge>
                ))}
                {projectNames.length > 3 && (
                  <Badge variant="outline" className="text-[10px]">
                    +{projectNames.length - 3}
                  </Badge>
                )}
              </>
            ) : (
              <Badge variant="outline" className="text-[10px] text-muted-foreground">
                未配置项目
              </Badge>
            )}
          </div>
        )}

        {m.hci_last_error && (
          <div className="truncate rounded bg-destructive/10 px-2 py-1 text-[11px] text-destructive" title={m.hci_last_error}>
            {m.hci_last_error}
          </div>
        )}

        {/* 底部操作条 */}
        <div className="flex flex-wrap items-center justify-between gap-1 border-t pt-2">
          <div className="flex items-center gap-0.5">
            {canConsole && actions.perms.console && (
              <Button
                type="button"
                size="icon"
                variant="ghost"
                className="size-7"
                data-testid={`open-console-btn-${m.machine_code}`}
                title={managed ? '在顶部标签页打开远程控制台' : '在顶部标签页打开远程控制台（Agent RFB）'}
                onClick={() => openTab({ machineCode: m.machine_code, label: machineDisplayName(m) })}
              >
                <MonitorPlay className="size-3.5 text-primary" />
              </Button>
            )}
            {managed && stopped && actions.perms.powerOn && (
              <Button size="icon" variant="ghost" className="size-7" disabled={deleting} title={deleting ? '机器正在删除中' : '开机'} onClick={actions.onPowerOn}>
                <Power className="size-3.5 text-emerald-600" />
              </Button>
            )}
            {managed && !stopped && actions.perms.powerOff && (
              <Button size="icon" variant="ghost" className="size-7" disabled={deleting} title={deleting ? '机器正在删除中' : '关机'} onClick={actions.onPowerOff}>
                <PowerOff className="size-3.5 text-amber-600" />
              </Button>
            )}
            {actions.perms.maint && (
              <Button
                size="icon"
                variant={inMaint ? 'secondary' : 'ghost'}
                className="size-7"
                disabled={!online || deleting}
                title={deleting ? '机器正在删除中' : inMaint ? '退出维护模式' : '开启维护模式（防派发与自动关机）'}
                onClick={actions.onToggleMaint}
              >
                <Wrench className="size-3.5" />
              </Button>
            )}
            {actions.perms.debug && (
              <Button
                type="button"
                size="icon"
                variant="ghost"
                className="size-7"
                disabled={!online || deleting}
                data-testid={`open-terminal-btn-${m.machine_code}`}
                title={deleting ? '机器正在删除中' : '在顶部标签页打开交互式终端'}
                onClick={actions.onOpenDebug}
              >
                <Terminal className="size-3.5" />
              </Button>
            )}
            {actions.perms.files && (
              <Button size="icon" variant="ghost" className="size-7" disabled={!online || deleting} title={deleting ? '机器正在删除中' : '远程文件'} onClick={actions.onOpenFiles}>
                <FolderOpen className="size-3.5" />
              </Button>
            )}
            {actions.perms.update && (
              <Button
                size="icon"
                variant="ghost"
                className="size-7"
                disabled={!online || deleting}
                title={
                  deleting
                    ? '机器正在删除中'
                    : m.agent_update_status === 'update_available' && m.latest_agent_version
                      ? `升级到 v${m.latest_agent_version}`
                      : 'Agent 原子升级'
                }
                onClick={actions.onOpenUpdate}
              >
                <ArrowUpCircle
                  className={`size-3.5 ${m.agent_update_status === 'update_available' ? 'text-amber-600 dark:text-amber-400' : ''}`}
                />
              </Button>
            )}
          </div>
          <div className="flex items-center gap-0.5">
            <Button size="icon" variant="ghost" className="size-7" title="详情与配置" onClick={actions.onOpenDetail}>
              <Settings2 className="size-3.5" />
            </Button>
            {actions.perms.del && (
              <Button
                size="icon"
                variant="ghost"
                className="size-7 text-destructive hover:text-destructive"
                disabled={deleting}
                title={deleting ? '机器正在删除中' : '删除机器'}
                onClick={actions.onDelete}
              >
                <Trash2 className="size-3.5" />
              </Button>
            )}
          </div>
        </div>
      </CardContent>
    </Card>
  )
}
