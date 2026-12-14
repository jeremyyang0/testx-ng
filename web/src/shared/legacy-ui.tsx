import { useState, type ComponentProps, type ReactNode } from 'react'
import { Link } from 'react-router-dom'
import {
  ArrowLeft,
  ChevronLeft,
  ChevronRight,
  ChevronsLeft,
  ChevronsRight,
  LoaderCircle,
  SearchX,
} from 'lucide-react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { TableCell, TableRow } from '@/components/ui/table'
import { cn } from '@/lib/utils'

export function safeHref(raw?: string | null): string | undefined {
  const value = String(raw || '').trim()
  if (!value) return undefined
  if (value.startsWith('/')) return value
  try {
    const parsed = new URL(value)
    if (parsed.protocol === 'http:' || parsed.protocol === 'https:') return parsed.href
  } catch {
    return undefined
  }
  return undefined
}

export function Page({
  title,
  actions,
  children,
  back,
}: {
  title: string
  actions?: ReactNode
  children: ReactNode
  back?: string
}) {
  return (
    <div className="mx-auto flex max-w-7xl min-w-0 flex-col gap-5">
      <div className="page-heading">
        <div className="flex min-w-0 items-center gap-2">
          {back && (
            <Button variant="ghost" size="icon" asChild>
              <Link to={back} aria-label="返回列表">
                <ArrowLeft className="size-4" />
              </Link>
            </Button>
          )}
          <h1>{title}</h1>
        </div>
        <div className="flex flex-wrap items-center gap-2">{actions}</div>
      </div>
      {children}
    </div>
  )
}

export function IconButton({
  label,
  children,
  variant = 'ghost',
  size = 'icon',
  ...props
}: Omit<ComponentProps<typeof Button>, 'aria-label'> & { label: string }) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button type="button" variant={variant} size={size} aria-label={label} {...props}>
          {children}
        </Button>
      </TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  )
}

export function Editor({
  open,
  onOpenChange,
  title,
  children,
  wide = false,
  className,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  title: string
  children: ReactNode
  wide?: boolean
  className?: string
}) {
  return wide ? (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent className={cn('editor-sheet p-0', className)}>
        <SheetHeader className="border-b px-6 py-4 pr-14">
          <SheetTitle>{title}</SheetTitle>
          <SheetDescription className="sr-only">{title}</SheetDescription>
        </SheetHeader>
        <div className="editor-body">{children}</div>
      </SheetContent>
    </Sheet>
  ) : (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className={cn('max-h-[90dvh] overflow-y-auto sm:max-w-xl', className)}>
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription className="sr-only">{title}</DialogDescription>
        </DialogHeader>
        {children}
      </DialogContent>
    </Dialog>
  )
}

export function ConfirmDialog({
  value,
  onClose,
  onConfirm,
}: {
  value: { title: string; description?: string } | null
  onClose: () => void
  onConfirm: () => Promise<unknown>
}) {
  const [pending, setPending] = useState(false)
  const confirm = async () => {
    setPending(true)
    try {
      await onConfirm()
      onClose()
    } catch (error) {
      toast.error(error instanceof Error ? error.message : '操作失败')
    } finally {
      setPending(false)
    }
  }
  return (
    <AlertDialog
      open={Boolean(value)}
      onOpenChange={(open) => {
        if (!open && !pending) onClose()
      }}
    >
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{value?.title}</AlertDialogTitle>
          <AlertDialogDescription>{value?.description || '此操作提交后会立即生效。'}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel disabled={pending}>取消</AlertDialogCancel>
          <Button onClick={() => void confirm()} disabled={pending}>
            {pending && <LoaderCircle className="mr-1.5 size-4 animate-spin" />}
            确认
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}

export function EmptyTableRow({
  colSpan,
  title = '暂无数据',
  description = '当前条件下没有记录',
}: {
  colSpan: number
  title?: string
  description?: string
}) {
  return (
    <TableRow>
      <TableCell colSpan={colSpan}>
        <Empty className="min-h-44">
          <EmptyHeader>
            <EmptyMedia variant="icon">
              <SearchX />
            </EmptyMedia>
            <EmptyTitle>{title}</EmptyTitle>
            <EmptyDescription>{description}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      </TableCell>
    </TableRow>
  )
}

export function TablePagination({
  total,
  page,
  pageSize,
  onPageChange,
  onPageSizeChange,
}: {
  total: number
  page: number
  pageSize: number
  onPageChange: (page: number) => void
  onPageSizeChange: (pageSize: number) => void
}) {
  const pages = Math.max(1, Math.ceil(total / pageSize))
  const current = Math.min(Math.max(1, page), pages)
  return (
    <div className="table-pagination">
      <span className="text-muted-foreground">共 {total} 条</span>
      <div className="flex items-center gap-2">
        <div className="w-24">
          <Select value={String(pageSize)} onValueChange={(v) => onPageSizeChange(Number(v))}>
            <SelectTrigger className="h-8 w-full text-xs" aria-label="每页条数">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {[10, 20, 50, 100].map((size) => (
                <SelectItem key={size} value={String(size)}>
                  {size} 条
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <span className="tabular-nums">
          {current} / {pages}
        </span>
        <IconButton label="第一页" size="icon-sm" disabled={current <= 1} onClick={() => onPageChange(1)}>
          <ChevronsLeft className="size-4" />
        </IconButton>
        <IconButton label="上一页" size="icon-sm" disabled={current <= 1} onClick={() => onPageChange(current - 1)}>
          <ChevronLeft className="size-4" />
        </IconButton>
        <IconButton label="下一页" size="icon-sm" disabled={current >= pages} onClick={() => onPageChange(current + 1)}>
          <ChevronRight className="size-4" />
        </IconButton>
        <IconButton label="最后一页" size="icon-sm" disabled={current >= pages} onClick={() => onPageChange(pages)}>
          <ChevronsRight className="size-4" />
        </IconButton>
      </div>
    </div>
  )
}
