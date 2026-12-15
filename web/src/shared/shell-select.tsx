import { Terminal } from 'lucide-react'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { cn } from '@/lib/utils'

export type ShellMode = 'auto' | 'cmd' | 'powershell' | 'bash' | 'sh'
export type ShellScope = 'any' | 'windows' | 'linux'

const SHELL_LABEL_MAP: Record<ShellMode, string> = {
  auto: '自动 (Win:CMD / Linux:Bash)',
  cmd: 'CMD',
  powershell: 'PowerShell',
  bash: 'Bash',
  sh: 'sh',
}

const SHELL_BADGE_MAP: Record<string, string> = {
  auto: '自动',
  cmd: 'CMD',
  powershell: 'PowerShell',
  bash: 'Bash',
  sh: 'sh',
}

export function isWindowsOS(osType?: string | null): boolean {
  return String(osType || '').trim().toLowerCase().startsWith('win')
}

export function inferShellScopeFromOS(osTypes?: string[] | string | null): ShellScope {
  const list = Array.isArray(osTypes)
    ? osTypes.map((s) => String(s || '').trim()).filter(Boolean)
    : osTypes
      ? [String(osTypes).trim()].filter(Boolean)
      : []
  if (list.length === 0) return 'any'
  const winCount = list.filter((os) => isWindowsOS(os)).length
  if (winCount === list.length) return 'windows'
  if (winCount === 0) return 'linux'
  return 'any'
}

export function defaultShellForScope(scope: ShellScope): ShellMode {
  if (scope === 'windows') return 'cmd'
  if (scope === 'linux') return 'bash'
  return 'auto'
}

export function getShellOptions(scope: ShellScope): Array<{ value: ShellMode; label: string }> {
  if (scope === 'windows') {
    return [
      { value: 'cmd', label: 'CMD' },
      { value: 'powershell', label: 'PowerShell' },
    ]
  }
  if (scope === 'linux') {
    return [
      { value: 'bash', label: 'Bash' },
      { value: 'sh', label: 'sh' },
      { value: 'powershell', label: 'PowerShell (pwsh)' },
    ]
  }
  return [
    { value: 'auto', label: '自动 (Win:CMD / Linux:Bash)' },
    { value: 'cmd', label: 'CMD (Windows)' },
    { value: 'powershell', label: 'PowerShell' },
    { value: 'bash', label: 'Bash (Linux)' },
    { value: 'sh', label: 'sh (Linux)' },
  ]
}

export function shellBadgeLabel(shell?: string | null): string {
  const key = String(shell || '').trim().toLowerCase()
  return SHELL_BADGE_MAP[key] || key || '自动'
}

export function ShellSelect({
  scope = 'any',
  value,
  onChange,
  className,
  ariaLabel = '命令行模式',
  disabled = false,
}: {
  scope?: ShellScope
  value?: string
  onChange: (next: ShellMode) => void
  className?: string
  ariaLabel?: string
  disabled?: boolean
}) {
  const baseOptions = getShellOptions(scope)
  const normalized = (String(value || '').trim().toLowerCase() || defaultShellForScope(scope)) as ShellMode
  const options = baseOptions.some((o) => o.value === normalized)
    ? baseOptions
    : [
        {
          value: normalized,
          label: SHELL_LABEL_MAP[normalized] || normalized,
        },
        ...baseOptions,
      ]

  return (
    <Select value={normalized} onValueChange={(v) => onChange(v as ShellMode)} disabled={disabled}>
      <SelectTrigger
        size="sm"
        aria-label={ariaLabel}
        className={cn('h-7 gap-1 px-2 font-mono text-xs', className)}
      >
        <Terminal className="size-3 shrink-0 text-muted-foreground" />
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        {options.map((opt) => (
          <SelectItem key={opt.value} value={opt.value} className="font-mono text-xs">
            {opt.label}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  )
}
