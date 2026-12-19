import { useCallback, useEffect, useId, useRef, useState } from 'react'
import { useWorkspaceShell } from './dock-context'

const PET_POS_KEY = 'testx:pet:position'
const PET_W = 66
const PET_H = 74
const MARGIN_X = 18
const MARGIN_TOP = 64
const MARGIN_BOTTOM = 18
const DRAG_THRESHOLD = 6

type Pos = { x: number; y: number }

function clampPos(x: number, y: number): Pos {
  if (typeof window === 'undefined') return { x, y }
  const maxX = Math.max(MARGIN_X, window.innerWidth - PET_W - MARGIN_X)
  const maxY = Math.max(MARGIN_TOP, window.innerHeight - PET_H - MARGIN_BOTTOM)
  return {
    x: Math.round(Math.min(maxX, Math.max(MARGIN_X, x))),
    y: Math.round(Math.min(maxY, Math.max(MARGIN_TOP, y))),
  }
}

function initialPos(): Pos {
  if (typeof window === 'undefined') return { x: 1120, y: 640 }
  try {
    const raw = localStorage.getItem(PET_POS_KEY)
    if (raw) {
      const parsed = JSON.parse(raw) as Partial<Pos>
      if (typeof parsed.x === 'number' && typeof parsed.y === 'number') {
        return clampPos(parsed.x, parsed.y)
      }
    }
  } catch {
    // ignore storage errors
  }
  return clampPos(window.innerWidth - PET_W - 28, window.innerHeight - PET_H - 28)
}

/** 迷你宠物头像（用于伴随智测 Dock 头部与菜单点缀）。 */
export function PetAvatar({ className = 'size-6' }: { className?: string }) {
  const uid = useId()
  return (
    <svg viewBox="0 0 66 68" className={className} aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-body`} x1="16%" y1="6%" x2="84%" y2="96%">
          <stop offset="0%" stopColor="var(--pet-ceramic-hi)" />
          <stop offset="56%" stopColor="var(--pet-ceramic-mid)" />
          <stop offset="100%" stopColor="var(--pet-ceramic-lo)" />
        </linearGradient>
        <linearGradient id={`${uid}-visor`} x1="0%" y1="0%" x2="0%" y2="100%">
          <stop offset="0%" stopColor="var(--pet-visor-hi)" />
          <stop offset="100%" stopColor="var(--pet-visor-lo)" />
        </linearGradient>
      </defs>
      <line x1="33" y1="16" x2="33" y2="8" stroke="var(--pet-ceramic-stroke)" strokeWidth="2.4" strokeLinecap="round" />
      <circle cx="33" cy="6.5" r="4" fill="var(--pet-orb)" />
      <rect x="8" y="15" width="50" height="44" rx="20" fill={`url(#${uid}-body)`} stroke="var(--pet-ceramic-stroke)" strokeWidth="1.5" />
      <rect x="14.5" y="24" width="37" height="23" rx="11.5" fill={`url(#${uid}-visor)`} />
      <circle cx="26" cy="35" r="3" fill="var(--pet-eye)" />
      <circle cx="40" cy="35" r="3" fill="var(--pet-eye)" />
    </svg>
  )
}

/**
 * 伴随智测页面宠物「小测」：
 * - 陶瓷雕塑机身 + 深邃玻璃面罩 + 视线跟随瞳孔 + 悬停笑眼 + 暖橙天线光珠。
 * - 支持全视口自由拖拽定位并持久化；点击后宠物优雅隐去并推开右侧伴随智测面板。
 */
export function PagePet({ visible }: { visible: boolean }) {
  const uid = useId()
  const { dockOpen, openDock, pageContext } = useWorkspaceShell()
  const [pos, setPos] = useState<Pos>(initialPos)
  const [dragging, setDragging] = useState(false)
  const [gaze, setGaze] = useState<{ dx: number; dy: number }>({ dx: 0, dy: 0 })

  const petRef = useRef<HTMLDivElement>(null)
  const dragRef = useRef<{
    pointerId: number
    startX: number
    startY: number
    originX: number
    originY: number
    moved: boolean
  } | null>(null)
  const rafRef = useRef(0)

  useEffect(() => {
    const onResize = () => setPos((current) => clampPos(current.x, current.y))
    window.addEventListener('resize', onResize)
    return () => window.removeEventListener('resize', onResize)
  }, [])

  const active = visible && !dockOpen
  useEffect(() => {
    if (!active) return
    const onMove = (event: PointerEvent) => {
      cancelAnimationFrame(rafRef.current)
      rafRef.current = requestAnimationFrame(() => {
        const box = petRef.current?.getBoundingClientRect()
        if (!box) return
        const cx = box.left + box.width / 2
        const cy = box.top + box.height / 2
        const angle = Math.atan2(event.clientY - cy, event.clientX - cx)
        const dist = Math.min(1, Math.hypot(event.clientX - cx, event.clientY - cy) / 260)
        setGaze({ dx: Math.cos(angle) * 2.4 * dist, dy: Math.sin(angle) * 1.8 * dist })
      })
    }
    window.addEventListener('pointermove', onMove, { passive: true })
    return () => {
      cancelAnimationFrame(rafRef.current)
      window.removeEventListener('pointermove', onMove)
    }
  }, [active])

  const persistPos = useCallback((next: Pos) => {
    try {
      localStorage.setItem(PET_POS_KEY, JSON.stringify(next))
    } catch {
      // ignore
    }
  }, [])

  if (!visible) return null

  const side = typeof window !== 'undefined' && pos.x < window.innerWidth / 2 ? 'left' : 'right'

  return (
    <div
      ref={petRef}
      role="button"
      tabIndex={dockOpen ? -1 : 0}
      aria-label="打开伴随智测"
      aria-hidden={dockOpen || undefined}
      data-testid="companion-pet"
      data-hidden={dockOpen ? 'true' : 'false'}
      data-dragging={dragging ? 'true' : 'false'}
      data-side={side}
      className="tx-pet outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:rounded-2xl"
      style={{ left: pos.x, top: pos.y }}
      onPointerDown={(event) => {
        if ((event.button ?? 0) !== 0 || dockOpen) return
        event.currentTarget.setPointerCapture?.(event.pointerId)
        dragRef.current = {
          pointerId: event.pointerId ?? 0,
          startX: event.clientX,
          startY: event.clientY,
          originX: pos.x,
          originY: pos.y,
          moved: false,
        }
      }}
      onPointerMove={(event) => {
        const state = dragRef.current
        if (!state || state.pointerId !== (event.pointerId ?? 0)) return
        const dx = event.clientX - state.startX
        const dy = event.clientY - state.startY
        if (!state.moved && Math.hypot(dx, dy) >= DRAG_THRESHOLD) {
          state.moved = true
          setDragging(true)
        }
        if (state.moved) {
          setPos(clampPos(state.originX + dx, state.originY + dy))
        }
      }}
      onPointerUp={(event) => {
        const state = dragRef.current
        if (!state || state.pointerId !== (event.pointerId ?? 0)) return
        dragRef.current = null
        if (event.currentTarget.hasPointerCapture?.(event.pointerId)) {
          event.currentTarget.releasePointerCapture?.(event.pointerId)
        }
        if (state.moved) {
          setDragging(false)
          const finalPos = clampPos(
            state.originX + (event.clientX - state.startX),
            state.originY + (event.clientY - state.startY),
          )
          setPos(finalPos)
          persistPos(finalPos)
        } else {
          openDock()
        }
      }}
      onPointerCancel={() => {
        dragRef.current = null
        setDragging(false)
      }}
      onKeyDown={(event) => {
        if (event.key === 'Enter' || event.key === ' ') {
          event.preventDefault()
          openDock()
        }
      }}
    >
      <div className="tx-pet-tip">
        <div className="font-medium">小测 · 伴随智测</div>
        <div className="text-[11px] text-muted-foreground">
          {pageContext ? `已关联「${pageContext.title}」` : '点击展开，拖动换位'}
        </div>
      </div>

      <div className="tx-pet-float">
        <svg
          viewBox="0 0 66 68"
          className="size-full overflow-visible drop-shadow-[0_6px_14px_rgba(0,0,0,0.12)] dark:drop-shadow-[0_8px_18px_rgba(0,0,0,0.45)]"
          aria-hidden="true"
        >
          <defs>
            <linearGradient id={`${uid}-shell`} x1="18%" y1="6%" x2="82%" y2="96%">
              <stop offset="0%" stopColor="var(--pet-ceramic-hi)" />
              <stop offset="58%" stopColor="var(--pet-ceramic-mid)" />
              <stop offset="100%" stopColor="var(--pet-ceramic-lo)" />
            </linearGradient>
            <linearGradient id={`${uid}-visor`} x1="0%" y1="0%" x2="0%" y2="100%">
              <stop offset="0%" stopColor="var(--pet-visor-hi)" />
              <stop offset="100%" stopColor="var(--pet-visor-lo)" />
            </linearGradient>
            <radialGradient id={`${uid}-orb`} cx="35%" cy="30%" r="68%">
              <stop offset="0%" stopColor="var(--pet-orb-hi)" />
              <stop offset="100%" stopColor="var(--pet-orb)" />
            </radialGradient>
            <radialGradient id={`${uid}-halo`} cx="50%" cy="50%" r="50%">
              <stop offset="0%" stopColor="var(--pet-orb)" stopOpacity="0.45" />
              <stop offset="100%" stopColor="var(--pet-orb)" stopOpacity="0" />
            </radialGradient>
          </defs>

          <g className="tx-pet-antenna">
            <circle cx="33" cy="6.5" r="8.5" fill={`url(#${uid}-halo)`} className="tx-pet-orb-glow" />
            <line x1="33" y1="16" x2="33" y2="9.5" stroke="var(--pet-ceramic-stroke)" strokeWidth="2.2" strokeLinecap="round" />
            <circle cx="33" cy="6.5" r="3.6" fill={`url(#${uid}-orb)`} />
            <circle cx="31.9" cy="5.4" r="1.1" fill="#ffffff" fillOpacity="0.72" />
          </g>

          <rect x="4.5" y="30" width="5" height="13" rx="2.5" fill={`url(#${uid}-shell)`} stroke="var(--pet-ceramic-stroke)" strokeWidth="1" />
          <rect x="56.5" y="30" width="5" height="13" rx="2.5" fill={`url(#${uid}-shell)`} stroke="var(--pet-ceramic-stroke)" strokeWidth="1" />

          <rect
            x="8"
            y="15"
            width="50"
            height="44"
            rx="21"
            fill={`url(#${uid}-shell)`}
            stroke="var(--pet-ceramic-stroke)"
            strokeWidth="1.25"
          />
          <path
            d="M 18 20 Q 33 16.8 48 20"
            fill="none"
            stroke="#ffffff"
            strokeOpacity="0.65"
            strokeWidth="2"
            strokeLinecap="round"
          />

          <rect x="14" y="23.5" width="38" height="24" rx="12" fill={`url(#${uid}-visor)`} />
          <path
            d="M 19 26.5 Q 28 24.8 38 26.5"
            fill="none"
            stroke="#ffffff"
            strokeOpacity="0.14"
            strokeWidth="1.5"
            strokeLinecap="round"
          />

          <ellipse cx="19.5" cy="41.5" rx="3.2" ry="1.8" fill="var(--pet-cheek)" />
          <ellipse cx="46.5" cy="41.5" rx="3.2" ry="1.8" fill="var(--pet-cheek)" />

          <g transform={`translate(${gaze.dx.toFixed(2)}, ${gaze.dy.toFixed(2)})`}>
            <g className="tx-pet-eyes tx-pet-eye-normal">
              <rect x="23" y="31.2" width="5.2" height="7.6" rx="2.6" fill="var(--pet-eye)" />
              <rect x="37.8" y="31.2" width="5.2" height="7.6" rx="2.6" fill="var(--pet-eye)" />
              <circle cx="24.7" cy="33.1" r="1.1" fill="#ffffff" />
              <circle cx="39.5" cy="33.1" r="1.1" fill="#ffffff" />
            </g>
            <g className="tx-pet-eye-happy">
              <path d="M 22.4 36.2 Q 25.6 31.8 28.8 36.2" fill="none" stroke="var(--pet-eye)" strokeWidth="2.4" strokeLinecap="round" />
              <path d="M 37.2 36.2 Q 40.4 31.8 43.6 36.2" fill="none" stroke="var(--pet-eye)" strokeWidth="2.4" strokeLinecap="round" />
            </g>
          </g>
        </svg>
      </div>
      <div className="tx-pet-shadow" aria-hidden="true" />
    </div>
  )
}
