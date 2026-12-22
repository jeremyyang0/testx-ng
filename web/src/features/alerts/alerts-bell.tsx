import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { AlertTriangle, Bell, CheckCheck, CheckCircle2, Info, XCircle } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime } from '@/lib/api'
import { useAuth } from '@/app/auth'
import { Button } from '@/components/ui/button'
import { Badge } from '@/components/ui/badge'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { ScrollArea } from '@/components/ui/scroll-area'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'

import { cn } from '@/lib/utils'

function LevelIcon({ level }: { level: string }) {
  switch (level) {
    case 'critical':
    case 'error':
      return <XCircle className="mt-0.5 size-4 shrink-0 text-destructive" />
    case 'warning':
      return <AlertTriangle className="mt-0.5 size-4 shrink-0 text-amber-500" />
    default:
      return <Info className="mt-0.5 size-4 shrink-0 text-blue-500" />
  }
}

export function AlertsBell({
  side = 'bottom',
  align = 'end',
  triggerClassName,
}: {
  side?: 'top' | 'right' | 'bottom' | 'left'
  align?: 'start' | 'center' | 'end'
  triggerClassName?: string
} = {}) {
  const qc = useQueryClient()
  const { me, can } = useAuth()
  const [open, setOpen] = useState(false)
  const [filter, setFilter] = useState<'open' | 'all'>('open')
  const canRead = !me.guest && can('get/api/v1/alerts')
  const canResolve = !me.guest && can('post/api/v1/alerts/{id}/resolve')

  const { data: unread } = useQuery({
    queryKey: ['system-alerts-count'],
    queryFn: api.getOpenAlertsCount,
    enabled: canRead,
    refetchInterval: 15000,
  })

  const { data: listResp, isFetching } = useQuery({
    queryKey: ['system-alerts', filter],
    queryFn: () => api.listSystemAlerts(filter === 'open' ? 'open' : '', '', 50),
    enabled: canRead && open,
  })

  const resolveOne = useMutation({
    mutationFn: (id: string) => api.resolveSystemAlert(id),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ['system-alerts'] })
      void qc.invalidateQueries({ queryKey: ['system-alerts-count'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const resolveAll = useMutation({
    mutationFn: () => api.resolveSystemAlertsBatch([]),
    onSuccess: (res) => {
      toast.success(`已标记 ${res.resolved} 条告警为已处理`)
      void qc.invalidateQueries({ queryKey: ['system-alerts'] })
      void qc.invalidateQueries({ queryKey: ['system-alerts-count'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  if (!canRead) return null
  const openCount = unread?.open_count ?? listResp?.open_count ?? 0
  const items = listResp?.items || []

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button
          variant="ghost"
          size="icon"
          className={cn('relative size-8', triggerClassName)}
          aria-label="系统告警通知"
          title="系统告警通知"
        >
          <Bell className="size-4" />
          {openCount > 0 && (
            <span className="absolute -right-0.5 -top-0.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-destructive px-1 text-[10px] font-semibold text-destructive-foreground">
              {openCount > 99 ? '99+' : openCount}
            </span>
          )}
        </Button>
      </PopoverTrigger>
      <PopoverContent side={side} align={align} sideOffset={8} className="w-[400px] p-0">
        <div className="flex items-center justify-between border-b px-3.5 py-2.5">
          <div className="flex items-center gap-2">
            <span className="text-sm font-semibold">系统告警</span>
            {openCount > 0 && <Badge variant="destructive">{openCount} 待处理</Badge>}
          </div>
          <div className="flex items-center gap-1.5">
            <Tabs value={filter} onValueChange={(v) => setFilter(v as 'open' | 'all')}>
              <TabsList className="h-7">
                <TabsTrigger value="open" className="px-2 text-xs">
                  未处理
                </TabsTrigger>
                <TabsTrigger value="all" className="px-2 text-xs">
                  全部
                </TabsTrigger>
              </TabsList>
            </Tabs>
            {canResolve && openCount > 0 && (
              <Button
                variant="ghost"
                size="sm"
                className="h-7 px-2 text-xs"
                onClick={() => resolveAll.mutate()}
                disabled={resolveAll.isPending}
                title="全部标为已处理"
              >
                <CheckCheck className="size-3.5" />
              </Button>
            )}
          </div>
        </div>
        <ScrollArea className="h-80">
          {items.length === 0 ? (
            <div className="flex h-64 flex-col items-center justify-center gap-2 text-xs text-muted-foreground">
              <CheckCircle2 className="size-7 text-emerald-500/70" />
              <span>{isFetching ? '加载中...' : '暂无告警记录'}</span>
            </div>
          ) : (
            <div className="divide-y">
              {items.map((a) => (
                <div key={a.id} className="flex items-start gap-2.5 px-3.5 py-2.5 hover:bg-muted/40">
                  <LevelIcon level={a.level} />
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex items-center justify-between gap-2">
                      <span className="truncate text-xs font-medium">{a.title}</span>
                      <Badge variant="outline" className="shrink-0 text-[10px]">
                        {a.source}
                      </Badge>
                    </div>
                    <p className="break-words text-xs text-muted-foreground">{a.message}</p>
                    <div className="flex items-center justify-between pt-0.5 text-[11px] text-muted-foreground">
                      <span>{formatTime(a.updated_at || a.created_at)}</span>
                      {a.status === 'open' ? (
                        canResolve && (
                          <Button
                            variant="ghost"
                            size="sm"
                            className="h-6 px-2 text-[11px]"
                            onClick={() => resolveOne.mutate(a.id)}
                            disabled={resolveOne.isPending}
                          >
                            标记已处理
                          </Button>
                        )
                      ) : (
                        <span className="text-emerald-600 dark:text-emerald-400">
                          已处理{a.resolved_by ? ` · ${a.resolved_by}` : ''}
                        </span>
                      )}
                    </div>
                  </div>
                </div>
              ))}
            </div>
          )}
        </ScrollArea>
      </PopoverContent>
    </Popover>
  )
}
