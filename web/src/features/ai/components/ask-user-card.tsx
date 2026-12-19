import { useState } from 'react'
import { Check, MessageCircleQuestion, Send, X } from 'lucide-react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { cn } from '@/lib/utils'
import { aiApi } from '../api'
import type { AskUserRequestPayload } from '../types'

export function AskUserCard({
  sessionId,
  request,
  onResolved,
}: {
  sessionId: string
  request: AskUserRequestPayload
  onResolved: (requestId: string) => void
}) {
  const options = request.options ?? []
  const mode = options.length > 0 ? (request.multi_select ? 'multi_select' : 'select') : 'input'
  const allowCustom = request.allow_custom !== false
  const [selected, setSelected] = useState<string[]>([])
  const [customText, setCustomText] = useState('')
  const [submitting, setSubmitting] = useState(false)

  const toggleOption = (val: string) => {
    if (mode === 'select') {
      setSelected((prev) => (prev[0] === val ? [] : [val]))
    } else {
      setSelected((prev) => (prev.includes(val) ? prev.filter((item) => item !== val) : [...prev, val]))
    }
  }

  const trimmed = customText.trim()
  const canSubmit =
    mode === 'input'
      ? Boolean(trimmed)
      : selected.length > 0 || Boolean(trimmed)

  const sendAnswer = async (answer: unknown) => {
    setSubmitting(true)
    try {
      await aiApi.uiResponse(sessionId, request.request_id, answer)
      onResolved(request.request_id)
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setSubmitting(false)
    }
  }

  const handleSubmit = () => {
    if (!canSubmit || submitting) return
    if (mode === 'input') {
      void sendAnswer({ custom_text: trimmed, confirmed: true })
      return
    }
    void sendAnswer({
      confirmed: true,
      selected,
      ...(trimmed ? { custom_text: trimmed } : {}),
    })
  }

  const badgeLabel =
    mode === 'multi_select' ? '可多选' : mode === 'select' ? '请选择一项' : '需要补充'

  return (
    <section
      aria-label="询问用户确认"
      data-testid="ask-user-card"
      className="tx-ctx-swap mb-2.5 overflow-hidden rounded-xl border border-primary/20 bg-card shadow-sm"
    >
      <div className="flex items-start gap-2.5 border-b bg-muted/45 px-3.5 py-2.5">
        <MessageCircleQuestion className="mt-0.5 size-4 shrink-0 text-primary" />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-sm font-medium leading-snug text-foreground">{request.question}</h3>
            <Badge variant="secondary" className="h-5 px-1.5 text-[10px] font-normal">
              {badgeLabel}
            </Badge>
          </div>
        </div>
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          aria-label="跳过并取消询问"
          title="取消询问"
          disabled={submitting}
          onClick={() => void sendAnswer({ cancelled: true })}
        >
          <X className="size-3.5" />
        </Button>
      </div>

      <div className="space-y-2.5 px-3.5 py-3">
        {options.length > 0 && (
          <div role={mode === 'select' ? 'radiogroup' : 'group'} aria-label={request.question} className="space-y-1.5">
            {options.map((option, index) => {
              const val = option.value ?? option.label
              const checked = selected.includes(val)
              return (
                <button
                  key={val}
                  type="button"
                  role={mode === 'select' ? 'radio' : 'checkbox'}
                  aria-checked={checked}
                  disabled={submitting}
                  onClick={() => toggleOption(val)}
                  className={cn(
                    'flex w-full items-start gap-2.5 rounded-lg border px-3 py-2 text-left transition-colors',
                    checked
                      ? 'border-primary/60 bg-primary/5 text-foreground'
                      : 'border-border/80 bg-background/60 text-foreground/90 hover:bg-muted/60',
                  )}
                >
                  <span
                    className={cn(
                      'mt-0.5 flex size-4 shrink-0 items-center justify-center border text-[10px] font-mono tabular-nums transition-colors',
                      mode === 'select' ? 'rounded-full' : 'rounded-[4px]',
                      checked
                        ? 'border-primary bg-primary text-primary-foreground'
                        : 'border-muted-foreground/35 text-muted-foreground',
                    )}
                  >
                    {checked ? <Check className="size-2.5 stroke-[2.5]" /> : index + 1}
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="block text-xs font-medium leading-5">{option.label}</span>
                    {option.description && (
                      <span className="mt-0.5 block text-[11px] leading-4 text-muted-foreground">
                        {option.description}
                      </span>
                    )}
                  </span>
                </button>
              )
            })}
          </div>
        )}

        {(mode === 'input' || allowCustom) && (
          <Input
            aria-label={mode === 'input' ? '回复内容' : '补充说明'}
            value={customText}
            autoFocus={mode === 'input'}
            disabled={submitting}
            placeholder={mode === 'input' ? '请输入你的回复…' : '其他想法或补充说明（可选）…'}
            className="h-8 text-xs"
            onChange={(e) => setCustomText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault()
                handleSubmit()
              }
            }}
          />
        )}

        <div className="flex flex-wrap items-center justify-end gap-2 pt-0.5">
          <Button
            type="button"
            variant="ghost"
            size="xs"
            disabled={submitting}
            onClick={() => void sendAnswer({ cancelled: true })}
          >
            取消
          </Button>
          <Button type="button" size="xs" disabled={!canSubmit || submitting} onClick={handleSubmit}>
            <Send className="size-3" />
            <span>提交回复</span>
          </Button>
        </div>
      </div>
    </section>
  )
}
