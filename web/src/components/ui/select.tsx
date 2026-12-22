import * as React from "react"
import { cn } from "cn"
import { Popover as PopoverPrimitive } from "radix-ui"
import { CheckIcon, ChevronsUpDownIcon, SearchIcon, XIcon } from "lucide-react"

interface SelectItemMeta {
  value: string
  label: React.ReactNode
  searchText: string
  disabled: boolean
}

interface SelectContextValue {
  value: string | undefined
  onSelect: (next: string) => void
  open: boolean
  setOpen: (next: boolean) => void
  disabled: boolean
  searchable: boolean
  searchPlaceholder: string
  emptyText: string
  query: string
  setQuery: (next: string) => void
  normalizedQuery: string
  items: SelectItemMeta[]
  itemMap: Map<string, SelectItemMeta>
  visibleItems: SelectItemMeta[]
  enabledVisibleItems: SelectItemMeta[]
  highlightedValue: string | null
  setHighlightedValue: (next: string | null) => void
  triggerRef: React.RefObject<HTMLButtonElement | null>
}

const SelectContext = React.createContext<SelectContextValue | null>(null)

function useSelectContext(componentName: string): SelectContextValue {
  const ctx = React.useContext(SelectContext)
  if (!ctx) {
    throw new Error(`${componentName} must be used within <Select>`)
  }
  return ctx
}

function extractNodeText(node: React.ReactNode): string {
  if (node == null || typeof node === "boolean") return ""
  if (typeof node === "string" || typeof node === "number") return String(node)
  if (Array.isArray(node)) {
    return node.map(extractNodeText).filter(Boolean).join(" ")
  }
  if (React.isValidElement(node)) {
    const props = node.props as { children?: React.ReactNode; label?: unknown }
    const childText = extractNodeText(props.children)
    if (childText) return childText
    if (typeof props.label === "string") return props.label
  }
  return ""
}

function matchesSearch(item: SelectItemMeta, normalizedQuery: string): boolean {
  if (!normalizedQuery) return true
  return (
    item.searchText.toLowerCase().includes(normalizedQuery) ||
    item.value.toLowerCase().includes(normalizedQuery)
  )
}

function collectSelectItems(nodes: React.ReactNode, out: SelectItemMeta[]): void {
  React.Children.forEach(nodes, (child) => {
    if (!React.isValidElement(child)) return
    if (child.type === SelectItem) {
      const props = child.props as SelectItemProps
      const rawVal = props.value == null ? "" : String(props.value)
      const text = (props.textValue ?? extractNodeText(props.children)).trim()
      out.push({
        value: rawVal,
        label: props.children,
        searchText: text || rawVal,
        disabled: Boolean(props.disabled),
      })
      return
    }
    const props = child.props as { children?: React.ReactNode }
    if (props && props.children !== undefined) {
      collectSelectItems(props.children, out)
    }
  })
}

export interface SelectProps {
  value?: string
  defaultValue?: string
  onValueChange?: (value: string) => void
  open?: boolean
  defaultOpen?: boolean
  onOpenChange?: (open: boolean) => void
  disabled?: boolean
  name?: string
  required?: boolean
  dir?: "ltr" | "rtl"
  searchable?: boolean
  searchPlaceholder?: string
  emptyText?: string
  children?: React.ReactNode
}

function Select({
  value: controlledValue,
  defaultValue,
  onValueChange,
  open: controlledOpen,
  defaultOpen = false,
  onOpenChange,
  disabled = false,
  name,
  required,
  searchable = true,
  searchPlaceholder = "搜索...",
  emptyText = "没有匹配项",
  children,
}: SelectProps) {
  const [uncontrolledValue, setUncontrolledValue] = React.useState<string | undefined>(defaultValue)
  const [uncontrolledOpen, setUncontrolledOpen] = React.useState<boolean>(defaultOpen)
  const [query, setQuery] = React.useState("")
  const [rawHighlightedValue, setRawHighlightedValue] = React.useState<string | null>(null)
  const triggerRef = React.useRef<HTMLButtonElement | null>(null)

  const value = controlledValue !== undefined ? controlledValue : uncontrolledValue
  const open = disabled ? false : controlledOpen !== undefined ? controlledOpen : uncontrolledOpen

  const items = React.useMemo(() => {
    const collected: SelectItemMeta[] = []
    collectSelectItems(children, collected)
    return collected
  }, [children])

  const itemMap = React.useMemo(() => {
    const map = new Map<string, SelectItemMeta>()
    for (const item of items) {
      map.set(item.value, item)
    }
    return map
  }, [items])

  const normalizedQuery = query.trim().toLowerCase()

  const visibleItems = React.useMemo(() => {
    if (!normalizedQuery) return items
    return items.filter((item) => matchesSearch(item, normalizedQuery))
  }, [items, normalizedQuery])

  const enabledVisibleItems = React.useMemo(
    () => visibleItems.filter((item) => !item.disabled),
    [visibleItems]
  )

  const setOpen = React.useCallback(
    (next: boolean) => {
      if (disabled && next) return
      if (controlledOpen === undefined) {
        setUncontrolledOpen(next)
      }
      onOpenChange?.(next)
      if (!next) {
        setQuery("")
        setRawHighlightedValue(null)
      }
    },
    [controlledOpen, disabled, onOpenChange]
  )

  const handleQueryChange = React.useCallback((next: string) => {
    setQuery(next)
    setRawHighlightedValue(null)
  }, [])

  const onSelect = React.useCallback(
    (next: string) => {
      if (controlledValue === undefined) {
        setUncontrolledValue(next)
      }
      onValueChange?.(next)
      setOpen(false)
    },
    [controlledValue, onValueChange, setOpen]
  )

  const highlightedValue = React.useMemo(() => {
    if (
      rawHighlightedValue !== null &&
      enabledVisibleItems.some((item) => item.value === rawHighlightedValue)
    ) {
      return rawHighlightedValue
    }
    if (
      !normalizedQuery &&
      value !== undefined &&
      enabledVisibleItems.some((item) => item.value === value)
    ) {
      return value
    }
    return enabledVisibleItems[0]?.value ?? null
  }, [rawHighlightedValue, enabledVisibleItems, normalizedQuery, value])

  const ctxValue = React.useMemo<SelectContextValue>(
    () => ({
      value,
      onSelect,
      open,
      setOpen,
      disabled,
      searchable,
      searchPlaceholder,
      emptyText,
      query,
      setQuery: handleQueryChange,
      normalizedQuery,
      items,
      itemMap,
      visibleItems,
      enabledVisibleItems,
      highlightedValue,
      setHighlightedValue: setRawHighlightedValue,
      triggerRef,
    }),
    [
      value,
      onSelect,
      open,
      setOpen,
      disabled,
      searchable,
      searchPlaceholder,
      emptyText,
      query,
      handleQueryChange,
      normalizedQuery,
      items,
      itemMap,
      visibleItems,
      enabledVisibleItems,
      highlightedValue,
    ]
  )

  return (
    <SelectContext.Provider value={ctxValue}>
      <PopoverPrimitive.Root open={open} onOpenChange={setOpen}>
        {children}
      </PopoverPrimitive.Root>
      {name ? (
        <input type="hidden" name={name} value={value ?? ""} required={required} disabled={disabled} />
      ) : null}
    </SelectContext.Provider>
  )
}

function SelectGroup({
  className,
  children,
  ...props
}: React.ComponentProps<"div">) {
  const { normalizedQuery } = useSelectContext("SelectGroup")

  const hasVisibleItem = React.useMemo(() => {
    if (!normalizedQuery) return true
    const groupItems: SelectItemMeta[] = []
    collectSelectItems(children, groupItems)
    return groupItems.some((item) => matchesSearch(item, normalizedQuery))
  }, [children, normalizedQuery])

  if (!hasVisibleItem) return null

  return (
    <div
      data-slot="select-group"
      role="group"
      className={cn("scroll-my-1", className)}
      {...props}
    >
      {children}
    </div>
  )
}

function SelectValue({
  placeholder,
  children,
  className,
  ...props
}: React.ComponentProps<"span"> & {
  placeholder?: React.ReactNode
}) {
  const { value, itemMap } = useSelectContext("SelectValue")
  const hasValue = value !== undefined && value !== ""
  const selected = hasValue ? itemMap.get(value) : undefined
  const content =
    children !== undefined
      ? children
      : selected
        ? selected.label
        : hasValue
          ? value
          : placeholder

  return (
    <span
      data-slot="select-value"
      data-placeholder={!hasValue || (!selected && !hasValue) ? "" : undefined}
      title={selected ? selected.searchText : typeof content === "string" ? content : undefined}
      className={cn(
        "flex min-w-0 flex-1 items-center gap-1.5 truncate text-left",
        !hasValue && "text-muted-foreground",
        className
      )}
      {...props}
    >
      {content}
    </span>
  )
}

function SelectTrigger({
  className,
  size = "default",
  children,
  disabled: triggerDisabled,
  onKeyDown,
  ...props
}: React.ComponentProps<"button"> & {
  size?: "sm" | "default"
}) {
  const { open, setOpen, disabled: rootDisabled, value, triggerRef } = useSelectContext("SelectTrigger")
  const isDisabled = Boolean(rootDisabled || triggerDisabled)
  const hasValue = value !== undefined && value !== ""

  const handleKeyDown = (e: React.KeyboardEvent<HTMLButtonElement>) => {
    onKeyDown?.(e)
    if (e.defaultPrevented || isDisabled) return
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault()
      setOpen(true)
    }
  }

  return (
    <PopoverPrimitive.Trigger asChild disabled={isDisabled}>
      <button
        ref={triggerRef}
        type="button"
        role="combobox"
        aria-expanded={open}
        aria-haspopup="listbox"
        data-slot="select-trigger"
        data-size={size}
        data-placeholder={!hasValue ? "" : undefined}
        disabled={isDisabled}
        onKeyDown={handleKeyDown}
        className={cn(
          "flex w-fit items-center justify-between gap-1.5 rounded-lg border border-input bg-transparent py-2 pr-2 pl-2.5 text-sm whitespace-nowrap transition-colors outline-none select-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:border-destructive aria-invalid:ring-3 aria-invalid:ring-destructive/20 data-placeholder:text-muted-foreground data-[size=default]:h-8 data-[size=sm]:h-7 data-[size=sm]:rounded-[min(var(--radius-md),10px)] dark:bg-input/30 dark:hover:bg-input/50 dark:aria-invalid:border-destructive/50 dark:aria-invalid:ring-destructive/40 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4",
          className
        )}
        {...props}
      >
        {children}
        <ChevronsUpDownIcon className="pointer-events-none size-4 shrink-0 text-muted-foreground opacity-70" />
      </button>
    </PopoverPrimitive.Trigger>
  )
}

export interface SelectContentProps
  extends Omit<React.ComponentProps<typeof PopoverPrimitive.Content>, "align"> {
  position?: "item-aligned" | "popper"
  align?: "start" | "center" | "end"
  searchable?: boolean
  searchPlaceholder?: string
  emptyText?: string
}

function SelectContent({
  className,
  children,
  position: _position,
  align = "start",
  sideOffset = 4,
  collisionPadding = 8,
  searchable: contentSearchable,
  searchPlaceholder: contentSearchPlaceholder,
  emptyText: contentEmptyText,
  onOpenAutoFocus,
  onCloseAutoFocus,
  ...props
}: SelectContentProps) {
  const {
    searchable: rootSearchable,
    searchPlaceholder: rootSearchPlaceholder,
    emptyText: rootEmptyText,
    query,
    setQuery,
    normalizedQuery,
    visibleItems,
    enabledVisibleItems,
    highlightedValue,
    setHighlightedValue,
    onSelect,
    setOpen,
    open,
    value,
    triggerRef,
  } = useSelectContext("SelectContent")

  const showSearch = contentSearchable ?? rootSearchable
  const resolvedPlaceholder = contentSearchPlaceholder ?? rootSearchPlaceholder
  const resolvedEmptyText = contentEmptyText ?? rootEmptyText

  const inputRef = React.useRef<HTMLInputElement | null>(null)
  const listRef = React.useRef<HTMLDivElement | null>(null)

  const scrollValueIntoView = React.useCallback((targetVal: string) => {
    const container = listRef.current
    if (!container) return
    const candidates = container.querySelectorAll<HTMLElement>("[data-select-item-value]")
    for (const el of candidates) {
      if (el.dataset.selectItemValue === targetVal) {
        el.scrollIntoView({ block: "nearest" })
        break
      }
    }
  }, [])

  React.useEffect(() => {
    if (!open || !value) return
    const frame = requestAnimationFrame(() => scrollValueIntoView(value))
    return () => cancelAnimationFrame(frame)
  }, [open, value, scrollValueIntoView])

  const handleKeyDown = (e: React.KeyboardEvent<HTMLElement>) => {
    if (e.key === "ArrowDown") {
      e.preventDefault()
      if (enabledVisibleItems.length === 0) return
      const idx = enabledVisibleItems.findIndex((item) => item.value === highlightedValue)
      const next = enabledVisibleItems[(idx + 1) % enabledVisibleItems.length]
      if (next) {
        setHighlightedValue(next.value)
        scrollValueIntoView(next.value)
      }
      return
    }
    if (e.key === "ArrowUp") {
      e.preventDefault()
      if (enabledVisibleItems.length === 0) return
      const idx = enabledVisibleItems.findIndex((item) => item.value === highlightedValue)
      const next =
        enabledVisibleItems[
          idx <= 0 ? enabledVisibleItems.length - 1 : idx - 1
        ]
      if (next) {
        setHighlightedValue(next.value)
        scrollValueIntoView(next.value)
      }
      return
    }
    if (e.key === "Enter") {
      if (highlightedValue !== null && enabledVisibleItems.some((i) => i.value === highlightedValue)) {
        e.preventDefault()
        onSelect(highlightedValue)
      }
      return
    }
    if (e.key === "Escape") {
      e.preventDefault()
      setOpen(false)
      triggerRef.current?.focus()
    }
  }

  return (
    <PopoverPrimitive.Portal>
      <PopoverPrimitive.Content
        data-slot="select-content"
        align={align}
        sideOffset={sideOffset}
        collisionPadding={collisionPadding}
        onOpenAutoFocus={(e) => {
          onOpenAutoFocus?.(e)
          if (!e.defaultPrevented && showSearch) {
            e.preventDefault()
            requestAnimationFrame(() => inputRef.current?.focus())
          }
        }}
        onCloseAutoFocus={(e) => {
          onCloseAutoFocus?.(e)
        }}
        onKeyDown={!showSearch ? handleKeyDown : undefined}
        className={cn(
          "z-[60] flex min-w-[max(var(--radix-popover-trigger-width),12rem)] max-w-[max(var(--radix-popover-trigger-width),min(24rem,calc(100vw-2rem)))] origin-(--radix-popover-content-transform-origin) flex-col overflow-hidden rounded-xl bg-popover p-0 text-popover-foreground shadow-md ring-1 ring-foreground/10 outline-hidden duration-100 data-[side=bottom]:slide-in-from-top-2 data-[side=left]:slide-in-from-right-2 data-[side=right]:slide-in-from-left-2 data-[side=top]:slide-in-from-bottom-2 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 data-closed:animate-out data-closed:fade-out-0 data-closed:zoom-out-95",
          className
        )}
        {...props}
      >
        {showSearch && (
          <div data-slot="select-search" className="border-b border-border/60 p-1.5">
            <div className="flex h-8 items-center gap-1.5 rounded-lg border border-input/40 bg-input/30 px-2.5 focus-within:border-ring/60">
              <SearchIcon className="size-3.5 shrink-0 text-muted-foreground opacity-60" />
              <input
                ref={inputRef}
                type="text"
                data-slot="select-search-input"
                aria-label={resolvedPlaceholder}
                placeholder={resolvedPlaceholder}
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                onKeyDown={handleKeyDown}
                className="w-full min-w-0 bg-transparent text-sm text-foreground outline-none placeholder:text-muted-foreground"
              />
              {query && (
                <button
                  type="button"
                  tabIndex={-1}
                  aria-label="清空搜索"
                  onClick={() => {
                    setQuery("")
                    inputRef.current?.focus()
                  }}
                  className="inline-flex size-4 shrink-0 items-center justify-center rounded-sm text-muted-foreground hover:text-foreground"
                >
                  <XIcon className="size-3" />
                </button>
              )}
            </div>
          </div>
        )}
        <div
          ref={listRef}
          role="listbox"
          data-slot="select-list"
          onWheel={(e) => e.stopPropagation()}
          onTouchMove={(e) => e.stopPropagation()}
          className="max-h-60 overflow-x-hidden overflow-y-auto p-1 [scrollbar-width:thin] [&::-webkit-scrollbar]:w-1.5 [&::-webkit-scrollbar-thumb]:rounded-full [&::-webkit-scrollbar-thumb]:bg-border"
        >
          {visibleItems.length === 0 ? (
            <div
              data-slot="select-empty"
              className="py-6 text-center text-sm text-muted-foreground"
            >
              {normalizedQuery ? resolvedEmptyText : "暂无可选项"}
            </div>
          ) : (
            children
          )}
        </div>
      </PopoverPrimitive.Content>
    </PopoverPrimitive.Portal>
  )
}

function SelectLabel({
  className,
  ...props
}: React.ComponentProps<"div">) {
  return (
    <div
      data-slot="select-label"
      className={cn("px-2 py-1.5 text-xs font-medium text-muted-foreground", className)}
      {...props}
    />
  )
}

export interface SelectItemProps extends Omit<React.ComponentProps<"div">, "onSelect"> {
  value: string
  disabled?: boolean
  textValue?: string
}

function SelectItem({
  className,
  children,
  value,
  disabled = false,
  textValue,
  onClick,
  onMouseEnter,
  ...props
}: SelectItemProps) {
  const {
    value: selectedValue,
    onSelect,
    normalizedQuery,
    highlightedValue,
    setHighlightedValue,
  } = useSelectContext("SelectItem")

  const rawVal = value == null ? "" : String(value)
  const searchText = React.useMemo(
    () => (textValue ?? extractNodeText(children)).trim() || rawVal,
    [textValue, children, rawVal]
  )

  if (
    normalizedQuery &&
    !searchText.toLowerCase().includes(normalizedQuery) &&
    !rawVal.toLowerCase().includes(normalizedQuery)
  ) {
    return null
  }

  const isSelected = selectedValue !== undefined && selectedValue === rawVal
  const isHighlighted = !disabled && highlightedValue === rawVal

  return (
    <div
      role="option"
      aria-selected={isSelected}
      aria-disabled={disabled || undefined}
      data-slot="select-item"
      data-select-item-value={rawVal}
      data-checked={isSelected ? "true" : undefined}
      data-highlighted={isHighlighted ? "true" : undefined}
      data-disabled={disabled ? "" : undefined}
      title={searchText}
      onMouseEnter={(e) => {
        onMouseEnter?.(e)
        if (!disabled) setHighlightedValue(rawVal)
      }}
      onClick={(e) => {
        onClick?.(e)
        if (disabled || e.defaultPrevented) return
        onSelect(rawVal)
      }}
      className={cn(
        "relative flex w-full cursor-default items-center gap-1.5 rounded-md py-1.5 pr-8 pl-2 text-sm outline-hidden select-none transition-colors data-[highlighted=true]:bg-accent data-[highlighted=true]:text-accent-foreground data-disabled:pointer-events-none data-disabled:opacity-50 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4",
        className
      )}
      {...props}
    >
      <span className="min-w-0 flex-1 truncate">{children}</span>
      <span className="pointer-events-none absolute right-2 flex size-4 items-center justify-center">
        {isSelected && <CheckIcon className="size-4" />}
      </span>
    </div>
  )
}

function SelectSeparator({
  className,
  ...props
}: React.ComponentProps<"div">) {
  const { normalizedQuery } = useSelectContext("SelectSeparator")
  if (normalizedQuery) return null
  return (
    <div
      data-slot="select-separator"
      role="separator"
      className={cn("pointer-events-none -mx-1 my-1 h-px bg-border", className)}
      {...props}
    />
  )
}

function SelectScrollUpButton() {
  return null
}

function SelectScrollDownButton() {
  return null
}

export {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectScrollDownButton,
  SelectScrollUpButton,
  SelectSeparator,
  SelectTrigger,
  SelectValue,
}
