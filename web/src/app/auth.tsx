import { createContext, useCallback, useContext, useEffect, useState, type ReactNode } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { api, getAuthToken, setAuthToken } from '@/lib/api'
import type { AuthMe } from '@/lib/types'

interface AuthContextValue {
  loading: boolean
  me: AuthMe
  hasToken: boolean
  reload: () => Promise<void>
  login: (username: string, password: string) => Promise<void>
  logout: () => Promise<void>
  can: (permission?: string) => boolean
  canMenu: (path: string) => boolean
}

const defaultMe: AuthMe = {
  auth_enabled: false,
  guest_read_enabled: true,
  authenticated: true,
  guest: false,
  username: 'admin',
  role: 'admin',
  is_superuser: true,
  menus: [],
  permissions: [],
}

const AuthContext = createContext<AuthContextValue>({
  loading: true,
  me: defaultMe,
  hasToken: false,
  reload: async () => {},
  login: async () => {},
  logout: async () => {},
  can: () => true,
  canMenu: () => true,
})

export function AuthProvider({ children }: { children: ReactNode }) {
  const qc = useQueryClient()
  const [loading, setLoading] = useState(true)
  const [me, setMe] = useState<AuthMe>(defaultMe)
  const [hasToken, setHasToken] = useState(() => Boolean(getAuthToken()))

  const reload = useCallback(async () => {
    setLoading(true)
    try {
      const info = await api.authMe()
      setMe({
        ...info,
        menus: info.menus || [],
        permissions: info.permissions || [],
      })
      setHasToken(Boolean(getAuthToken()))
    } catch {
      setMe(defaultMe)
    } finally {
      setLoading(false)
    }
  }, [])

  useEffect(() => {
    if (window.location.pathname.startsWith('/share/')) {
      setLoading(false)
      return
    }
    void reload()
  }, [reload])

  const login = useCallback(
    async (username: string, password: string) => {
      const res = await api.login(username, password)
      setAuthToken(res.access_token)
      setHasToken(true)
      qc.clear()
      await reload()
    },
    [qc, reload],
  )

  const logout = useCallback(async () => {
    setAuthToken('')
    setHasToken(false)
    qc.clear()
    await reload()
  }, [qc, reload])

  const can = useCallback(
    (permission?: string) => {
      if (!permission) return true
      if (me.is_superuser) return true
      if (!me.auth_enabled && !hasToken) return true
      const norm = permission.trim()
      if (me.guest && !norm.startsWith('get/')) return false
      return (me.permissions || []).includes(norm)
    },
    [me, hasToken],
  )

  const canMenu = useCallback(
    (path: string) => {
      if (me.is_superuser) return true
      if (!me.auth_enabled && !hasToken) return true
      return (me.menus || []).includes(path)
    },
    [me, hasToken],
  )

  return (
    <AuthContext.Provider value={{ loading, me, hasToken, reload, login, logout, can, canMenu }}>
      {children}
    </AuthContext.Provider>
  )
}

export const useAuth = () => useContext(AuthContext)
