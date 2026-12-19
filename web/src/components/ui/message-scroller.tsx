import * as React from "react"
import { ArrowDownIcon } from "lucide-react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"

type ScrollerCtxValue = {
  viewportRef: React.RefObject<HTMLDivElement | null>
  atEnd: boolean
  setAtEnd: (value: boolean) => void
  autoFollowRef: React.MutableRefObject<boolean>
  scrollToEnd: (opts?: { behavior?: ScrollBehavior }) => void
}

const ScrollerCtx = React.createContext<ScrollerCtxValue | null>(null)

export function useMessageScroller() {
  const ctx = React.useContext(ScrollerCtx)
  if (!ctx) {
    return {
      scrollToEnd: () => {},
      atEnd: true,
    }
  }
  return {
    scrollToEnd: ctx.scrollToEnd,
    atEnd: ctx.atEnd,
  }
}

export function MessageScrollerProvider({
  autoScroll = true,
  defaultScrollPosition = "end",
  children,
}: {
  autoScroll?: boolean
  defaultScrollPosition?: "start" | "end"
  children: React.ReactNode
}) {
  const viewportRef = React.useRef<HTMLDivElement | null>(null)
  const autoFollowRef = React.useRef(autoScroll && defaultScrollPosition === "end")
  const [atEnd, setAtEnd] = React.useState(true)

  const scrollToEnd = React.useCallback((opts?: { behavior?: ScrollBehavior }) => {
    const el = viewportRef.current
    if (!el) return
    autoFollowRef.current = true
    setAtEnd(true)
    el.scrollTo({ top: el.scrollHeight, behavior: opts?.behavior ?? "auto" })
  }, [])

  const value = React.useMemo<ScrollerCtxValue>(
    () => ({ viewportRef, atEnd, setAtEnd, autoFollowRef, scrollToEnd }),
    [atEnd, scrollToEnd],
  )

  return <ScrollerCtx.Provider value={value}>{children}</ScrollerCtx.Provider>
}

export function MessageScroller({ className, ...props }: React.ComponentProps<"div">) {
  return (
    <div
      data-slot="message-scroller"
      className={cn("group/message-scroller relative flex size-full min-h-0 flex-col overflow-hidden", className)}
      {...props}
    />
  )
}

export const MessageScrollerViewport = React.forwardRef<HTMLDivElement, React.ComponentProps<"div">>(
  function MessageScrollerViewport({ className, children, onScroll, onWheel, ...props }, forwardedRef) {
    const ctx = React.useContext(ScrollerCtx)
    const localRef = React.useRef<HTMLDivElement | null>(null)

    const setRef = React.useCallback(
      (node: HTMLDivElement | null) => {
        localRef.current = node
        if (ctx) {
          ;(ctx.viewportRef as React.MutableRefObject<HTMLDivElement | null>).current = node
        }
        if (typeof forwardedRef === "function") forwardedRef(node)
        else if (forwardedRef) forwardedRef.current = node
      },
      [ctx, forwardedRef],
    )

    React.useEffect(() => {
      const el = localRef.current
      if (!el || !ctx) return
      const ro = new ResizeObserver(() => {
        if (ctx.autoFollowRef.current) {
          el.scrollTop = el.scrollHeight
        }
      })
      const mo = new MutationObserver(() => {
        if (ctx.autoFollowRef.current) {
          el.scrollTop = el.scrollHeight
        }
      })
      if (el.firstElementChild) ro.observe(el.firstElementChild)
      mo.observe(el, { childList: true, subtree: true, characterData: true })
      if (ctx.autoFollowRef.current) {
        el.scrollTop = el.scrollHeight
      }
      return () => {
        ro.disconnect()
        mo.disconnect()
      }
    }, [ctx])

    return (
      <div
        ref={setRef}
        data-slot="message-scroller-viewport"
        className={cn(
          "size-full min-h-0 min-w-0 [scrollbar-gutter:stable] overflow-y-auto overscroll-contain",
          className,
        )}
        onWheel={(e) => {
          if (ctx) {
            const el = localRef.current
            if (e.deltaY === 0 || (el && el.scrollHeight - el.scrollTop - el.clientHeight > 48)) {
              ctx.autoFollowRef.current = false
            }
          }
          onWheel?.(e)
        }}
        onScroll={(e) => {
          if (ctx) {
            const el = e.currentTarget
            const dist = el.scrollHeight - el.scrollTop - el.clientHeight
            const nearEnd = dist <= 48
            ctx.setAtEnd(nearEnd)
            if (nearEnd) ctx.autoFollowRef.current = true
            else ctx.autoFollowRef.current = false
          }
          onScroll?.(e)
        }}
        {...props}
      >
        {children}
      </div>
    )
  },
)

export function MessageScrollerContent({ className, ...props }: React.ComponentProps<"div">) {
  return (
    <div
      data-slot="message-scroller-content"
      className={cn("flex h-max min-h-full flex-col gap-6", className)}
      {...props}
    />
  )
}

export function MessageScrollerItem({
  className,
  messageId,
  ...props
}: React.ComponentProps<"div"> & { messageId?: string }) {
  return (
    <div
      data-slot="message-scroller-item"
      data-message-id={messageId}
      className={cn("min-w-0 shrink-0", className)}
      {...props}
    />
  )
}

export function MessageScrollerButton({
  className,
  children,
  "aria-label": ariaLabel = "回到最新消息",
}: {
  className?: string
  children?: React.ReactNode
  "aria-label"?: string
}) {
  const ctx = React.useContext(ScrollerCtx)
  const active = ctx ? !ctx.atEnd : false
  return (
    <Button
      type="button"
      variant="secondary"
      size="icon-sm"
      aria-label={ariaLabel}
      data-slot="message-scroller-button"
      data-active={active ? "true" : "false"}
      onClick={() => ctx?.scrollToEnd({ behavior: "smooth" })}
      className={cn(
        "absolute bottom-4 left-1/2 -translate-x-1/2 rounded-full border border-border bg-background text-foreground shadow-sm transition-all duration-200 hover:bg-muted",
        active ? "translate-y-0 scale-100 opacity-100" : "pointer-events-none translate-y-4 scale-95 opacity-0",
        className,
      )}
    >
      {children ?? <ArrowDownIcon className="size-4" />}
    </Button>
  )
}
