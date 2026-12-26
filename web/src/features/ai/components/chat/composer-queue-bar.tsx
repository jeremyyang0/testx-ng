import { CornerDownRight, ListEnd, LoaderCircle, Trash2 } from 'lucide-react'
import { Button } from '@/components/ui/button'
import type { PendingSteerItem, QueuedMessage } from './render-blocks'

export function ComposerQueueBar({
  queuedSteers,
  queue,
  queuePaused,
  running,
  sending,
  archived,
  steeringId,
  onSteerQueued,
  onRemoveQueued,
  onResumeQueue,
}: {
  queuedSteers: PendingSteerItem[]
  queue: QueuedMessage[]
  queuePaused: boolean
  running: boolean
  sending: boolean
  archived: boolean
  steeringId: number | null
  onSteerQueued: (item: QueuedMessage) => void
  onRemoveQueued: (id: number) => void
  onResumeQueue: () => void
}) {
  if (queuedSteers.length === 0 && queue.length === 0) return null

  return (
    <div className="border-b bg-muted/60 text-xs" data-testid="workspace-activity">
      {queuedSteers.length > 0 && (
        <div
          role="status"
          data-testid="workspace-steer-status"
          className="flex h-8 items-center gap-2 px-3 text-muted-foreground"
        >
          <CornerDownRight className="size-3.5 shrink-0 text-primary" />
          <span className="truncate">
            已引导 {queuedSteers.length} 条，模型将在下一步读取
            {queuedSteers[0]?.text ? `：${queuedSteers[0].text}` : ''}
          </span>
        </div>
      )}
      {queue.length > 0 && (
        <ol aria-label="待发送消息" data-testid="workspace-queue-list" className="py-1">
          {queue.map((item, index) => {
            const hasExtras =
              item.attachments.length > 0 ||
              item.kbScopeChips.length > 0 ||
              item.contextMentions.length > 0
            const refCount = item.kbScopeChips.length + item.contextMentions.length
            return (
              <li
                key={item.id}
                data-testid="workspace-queued-message"
                className="group flex h-8 items-center gap-2 pr-1.5 pl-3"
              >
                <ListEnd className="size-3.5 shrink-0 text-muted-foreground" />
                <span className="w-4 shrink-0 font-mono text-[11px] tabular-nums text-muted-foreground">
                  {index + 1}
                </span>
                <span className="min-w-0 flex-1 truncate text-foreground/90" title={item.text}>
                  {item.text || '附件消息'}
                </span>
                {refCount > 0 && (
                  <span className="shrink-0 rounded bg-background/70 px-1.5 py-0.5 text-[10px] text-muted-foreground">
                    {refCount} 个引用
                  </span>
                )}
                {item.attachments.length > 0 && (
                  <span
                    className="shrink-0 rounded bg-background/70 px-1.5 py-0.5 text-[10px] text-muted-foreground"
                    title={item.attachments.map((f) => f.filename).join('、')}
                  >
                    {item.attachments.length} 个附件
                  </span>
                )}
                <Button
                  type="button"
                  variant="ghost"
                  size="xs"
                  data-testid="queued-steer-btn"
                  className="h-6 gap-1 px-1.5 text-xs font-normal text-muted-foreground hover:text-foreground"
                  disabled={steeringId !== null || sending || archived || (running && hasExtras)}
                  onClick={() => onSteerQueued(item)}
                  aria-label={`${running ? '引导' : '立即发送'}：${item.text || '附件消息'}`}
                  title={
                    running
                      ? hasExtras
                        ? '带知识范围、平台引用或附件的消息不能中途引导，将在当前回复结束后按顺序发送'
                        : '插入到当前回复，模型在下一步之前读取'
                      : '立即发送'
                  }
                >
                  {steeringId === item.id ? (
                    <LoaderCircle className="size-3.5 animate-spin" />
                  ) : (
                    <CornerDownRight className="size-3.5" />
                  )}
                  {running ? '引导' : '立即发送'}
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-xs"
                  data-testid="queued-delete-btn"
                  className="text-muted-foreground hover:text-destructive"
                  disabled={steeringId === item.id}
                  onClick={() => onRemoveQueued(item.id)}
                  aria-label={`删除：${item.text || '附件消息'}`}
                  title="删除"
                >
                  <Trash2 className="size-3.5" />
                </Button>
              </li>
            )
          })}
          {queuePaused && !running && (
            <li
              data-testid="workspace-queue-paused"
              className="flex h-7 items-center gap-2 pr-1.5 pl-3 text-muted-foreground"
            >
              <span className="flex-1">已暂停自动发送</span>
              <Button
                type="button"
                variant="ghost"
                size="xs"
                data-testid="queue-resume-btn"
                className="h-6 px-1.5 text-xs font-normal text-primary hover:text-primary"
                onClick={onResumeQueue}
              >
                继续发送
              </Button>
            </li>
          )}
        </ol>
      )}
    </div>
  )
}
