import { memo } from 'react'
import { Command, Monitor } from 'lucide-react'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import type { Machine } from '@/lib/types'

const windowsIcon = (
  <svg viewBox="0 0 24 24" fill="currentColor" className="size-4 shrink-0" aria-hidden="true">
    <path d="M2 4.5 10.5 3.3v8H2zm10-1.4L22 1.7v9.6H12zM2 12.8h8.5v8L2 19.6zm10 0h10v9.5L12 21z" />
  </svg>
)

const linuxIcon = (
  <svg viewBox="0 0 24 24" fill="currentColor" className="size-4 shrink-0" aria-hidden="true">
    <path d="M12.504 0c-.155 0-.315.008-.48.021-4.226.333-3.105 4.807-3.17 6.298-.076 1.092-.3 1.953-1.05 3.02-.885 1.051-2.127 2.75-2.716 4.521-.278.832-.41 1.684-.287 2.489a.424.424 0 00-.11.135c-.26.268-.45.6-.663.839-.199.199-.485.267-.797.4-.313.136-.658.269-.864.68-.09.189-.136.394-.132.602 0 .199.027.4.055.536.058.399.116.728.04.97-.249.68-.28 1.145-.106 1.484.174.334.535.47.94.601.81.2 1.91.135 2.774.6.926.466 1.866.67 2.616.47.526-.116.97-.464 1.208-.946.587-.003 1.23-.269 2.26-.334.699-.058 1.574.267 2.577.2.025.134.063.198.114.333l.003.003c.391.778 1.113 1.132 1.884 1.071.771-.06 1.592-.536 2.257-1.306.631-.765 1.683-1.084 2.378-1.503.348-.199.629-.469.649-.853.023-.4-.2-.811-.714-1.376v-.097l-.003-.003c-.17-.2-.25-.535-.338-.926-.085-.401-.182-.786-.492-1.046h-.003c-.059-.054-.123-.067-.188-.135a.357.357 0 00-.19-.064c.431-1.278.264-2.55-.173-3.694-.533-1.41-1.465-2.638-2.175-3.483-.796-1.005-1.576-1.957-1.56-3.368.026-2.152.236-6.133-3.544-6.139z" />
  </svg>
)

const kylinIcon = (
  <svg
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    strokeWidth="1.9"
    strokeLinecap="round"
    strokeLinejoin="round"
    className="size-3.5 shrink-0 text-destructive"
    aria-hidden="true"
  >
    <path d="M12 2.5 20 7v10l-8 4.5L4 17V7l8-4.5Z" />
    <path d="M8.5 7.5v9M8.5 12l6.2-4.2M10.8 10.6l4.4 5.9" />
  </svg>
)

export const MachineSystem = memo(function MachineSystem({
  machine,
  badge = false,
}: {
  machine: Pick<Machine, 'os_type' | 'os_raw' | 'arch'>
  badge?: boolean
}) {
  const raw = String(machine.os_type || '').trim()
  const isKylin = /kylin|麒麟/i.test(raw)
  const name = /windows|^win/i.test(raw)
    ? 'Windows'
    : isKylin
      ? '麒麟 Linux'
      : /linux|ubuntu|debian|centos|uos|统信|fedora|redhat|rocky|alma|arch/i.test(raw)
        ? 'Linux'
        : /darwin|mac/i.test(raw)
          ? 'macOS'
          : '未知系统'
  const label = [name, raw && raw !== name ? raw : '', machine.arch].filter(Boolean).join(' · ')
  return (
    <Tooltip disableHoverableContent>
      <TooltipTrigger asChild>
        <span
          role="img"
          aria-label={label}
          className={
            badge
              ? 'inline-flex max-w-44 items-center gap-1.5 rounded-md border bg-muted/50 px-2 py-0.5 text-xs font-medium text-foreground'
              : 'inline-flex max-w-36 items-center gap-1.5 text-muted-foreground'
          }
        >
          {name === 'Windows' ? (
            <span className="text-primary">{windowsIcon}</span>
          ) : isKylin ? (
            kylinIcon
          ) : name === 'Linux' ? (
            <span className="text-warning">{linuxIcon}</span>
          ) : name === 'macOS' ? (
            <Command className="size-3.5 shrink-0 text-foreground" />
          ) : (
            <Monitor className="size-3.5 shrink-0 text-muted-foreground" />
          )}
          <span className="truncate text-xs text-foreground">{raw || '-'}</span>
        </span>
      </TooltipTrigger>
      <TooltipContent>
        <div className="flex max-w-72 flex-col gap-1 break-all">
          <span className="font-medium">{label}</span>
          {machine.os_raw && machine.os_raw !== raw && (
            <span className="font-mono text-xs opacity-85">{machine.os_raw}</span>
          )}
          <span className="text-xs opacity-80">由 PZAgent 自动采集上报</span>
        </div>
      </TooltipContent>
    </Tooltip>
  )
})
