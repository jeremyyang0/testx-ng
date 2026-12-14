import type { Machine } from '@/lib/types'

export const HCI_POWER_POLICY_LABELS: Record<string, string> = {
  unmanaged: '未托管',
  elastic: '弹性调度',
  always_on: '常驻保护',
  manual: '仅手动控制',
}

export const HCI_POWER_STATE_LABELS: Record<string, string> = {
  running: '已开机',
  starting: '开机中',
  stopping: '关机中',
  stopped: '已关机待唤醒',
  suspended: '已挂起',
  unknown: '未知',
}

export function isHCIManaged(m: Machine): boolean {
  return Boolean(m.hci_cluster_id && m.hci_vm_id)
}

export function isManagedStopped(m: Machine): boolean {
  return isHCIManaged(m) && m.hci_power_state === 'stopped' && m.agent_status !== 'online'
}

export function isManagedPoweringOn(m: Machine): boolean {
  return isHCIManaged(m) && m.hci_power_state === 'starting'
}

export function isManagedPoweringOff(m: Machine): boolean {
  return isHCIManaged(m) && m.hci_power_state === 'stopping'
}

export function machineDisplayName(m: Machine): string {
  return m.name?.trim() || m.hostname?.trim() || m.hci_vm_name?.trim() || m.machine_code
}

export function machinePrimaryStatusKey(m: Machine): string {
  if (isManagedPoweringOn(m)) return 'starting'
  if (isManagedPoweringOff(m)) return 'stopping'
  if (isManagedStopped(m)) return 'powered_off_managed'
  if (m.agent_status !== 'online') return 'offline'
  return m.execution_status || 'unknown'
}

export function isMachineAvailable(m: Machine): boolean {
  return (
    m.agent_status === 'online' &&
    m.execution_status === 'idle' &&
    !['stopping', 'stopped'].includes(String(m.hci_power_state || ''))
  )
}

export function isMachineBusy(m: Machine): boolean {
  return m.agent_status === 'online' && ['running', 'preparing', 'stopping'].includes(m.execution_status)
}

export function isMachineAttention(m: Machine): boolean {
  return (
    m.execution_status === 'maintenance' ||
    isManagedPoweringOn(m) ||
    isManagedPoweringOff(m) ||
    Boolean(m.hci_last_error) ||
    (m.agent_status === 'online' && !m.screen_available)
  )
}

export interface MachineSummaryCounts {
  total: number
  favorites: number
  available: number
  busy: number
  poweredOffManaged: number
  attention: number
  offline: number
  hciManaged: number
}

export function computeMachineSummary(list: Machine[]): MachineSummaryCounts {
  const s: MachineSummaryCounts = {
    total: list.length,
    favorites: 0,
    available: 0,
    busy: 0,
    poweredOffManaged: 0,
    attention: 0,
    offline: 0,
    hciManaged: 0,
  }
  for (const m of list) {
    if (m.is_favorite) s.favorites++
    if (isHCIManaged(m)) s.hciManaged++
    if (isManagedStopped(m)) s.poweredOffManaged++
    else if (m.agent_status !== 'online' && !isManagedPoweringOn(m)) s.offline++
    if (isMachineAvailable(m)) s.available++
    if (isMachineBusy(m)) s.busy++
    if (isMachineAttention(m)) s.attention++
  }
  return s
}

export function machineStatusRank(m: Machine): number {
  if (isMachineAvailable(m)) return 0
  if (isMachineBusy(m)) return 1
  if (m.execution_status === 'maintenance') return 2
  if (isManagedPoweringOn(m) || isManagedPoweringOff(m)) return 3
  if (isManagedStopped(m)) return 4
  return 5
}
