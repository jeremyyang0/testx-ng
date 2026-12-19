import { useEffect, useRef, useState } from 'react'
import { Check, Copy, GitFork, Undo2 } from 'lucide-react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { MessageFooter } from '@/components/ui/message'
import { cn } from '@/lib/utils'

const COPIED_MS = 2500

export async function copyText(text: string) {
  if (navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text)
      return
    } catch {
      // fallback below
    }
  }
  const area = document.createElement('textarea')
  area.value = text
  area.setAttribute('readonly', '')
  area.style.position = 'fixed'
  area.style.opacity = '0'
  document.body.appendChild(area)
  area.select()
  try {
    if (!document.execCommand('copy')) throw new Error('浏览器不允许复制')
  } finally {
    document.body.removeChild(area)
  }
}

export function MessageActions({
  role,
  text,
  disabled,
  onFork,
  onRewind,
  reserve = false,
}: {
  role: 'user' | 'assistant'
  text: string
  disabled: boolean
  reserve?: boolean
  onFork?: () => Promise<void>
  onRewind?: () => Promise<void>
}) {
  const [copied, setCopied] = useState<'idle' | 'done' | 'leaving'>('idle')
  const [pending, setPending] = useState(false)
  const timers = useRef<number[]>([])
  useEffect(() => () => timers.current.forEach((timer) => window.clearTimeout(timer)), [])

  const copy = async () => {
    try {
      await copyText(text)
      timers.current.forEach((timer) => window.clearTimeout(timer))
      setCopied('done')
      timers.current = [
        window.setTimeout(() => setCopied('leaving'), COPIED_MS),
        window.setTimeout(() => setCopied('idle'), COPIED_MS + 260),
      ]
    } catch (cause) {
      toast.error((cause as Error).message)
    }
  }

  const run = async (action?: () => Promise<void>) => {
    if (!action) return
    setPending(true)
    try {
      await action()
    } catch (cause) {
      toast.error((cause as Error).message)
    } finally {
      setPending(false)
    }
  }

  return (
    <MessageFooter
      aria-hidden={reserve || undefined}
      className={cn(
        'gap-0.5 opacity-0 transition-opacity focus-within:opacity-100 group-hover/message:opacity-100',
        role === 'assistant' && 'px-0',
        reserve && 'invisible pointer-events-none',
      )}
    >
      <Button
        type="button"
        variant="ghost"
        size="icon-xs"
        aria-label={copied === 'idle' ? '复制' : '已复制'}
        title="复制"
        className="ws-press"
        onClick={() => void copy()}
      >
        {copied === 'idle' ? (
          <Copy />
        ) : (
          <Check className={cn('text-success', copied === 'done' ? 'ws-pop' : 'ws-fade-out')} />
        )}
      </Button>
      {role === 'assistant' && onFork && (
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          className="ws-press"
          aria-label="分叉为新会话"
          title="分叉为新会话"
          disabled={disabled || pending}
          onClick={() => void run(onFork)}
        >
          <GitFork />
        </Button>
      )}
      {role === 'user' && onRewind && (
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          className="ws-press"
          aria-label="回退到此消息之前"
          title="回退到此消息之前"
          disabled={disabled || pending}
          onClick={() => void run(onRewind)}
        >
          <Undo2 />
        </Button>
      )}
    </MessageFooter>
  )
}
