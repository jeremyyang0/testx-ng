import { createContext, useCallback, useContext, useEffect, useState, type ReactNode } from 'react'
import { api, setAuthToken } from '@/lib/api'
import type { AuthMe } from '@/lib/types'

interface AuthContextValue {
  loading: boolean
  me: AuthMe
  reload: () => Promise<void>
  login: (username: string, password: string) => Promise<void>
  logout: () => void
}

const defaultMe: AuthMe = { auth_enabled: false, authenticated: true, username: 'admin', role: 'admin' }

const AuthContext = createContext<AuthContextValue>({
  loading: true,
  me: defaultMe,
  reload: async () => {},
  login: async () => {},
  logout: () => {},
})

export function AuthProvider({ children }: { children: ReactNode }) {
  const [loading, setLoading] = useState(true)
  const [me, setMe] = useState<AuthMe>(defaultMe)

  const reload = useCallback(async () => {
    setLoading(true)
    try {
      const info = await api.authMe()
      setMe(info)
    } catch {
      setMe(defaultMe)
    } finally {
      setLoading(false)
    }
  }, [])

  useEffect(() => {
    void reload()
  }, [reload])

  const login = useCallback(async (username: string, password: string) => {
    const res = await api.login(username, password)
    setAuthToken(res.access_token)
    setMe({
      auth_enabled: true,
      authenticated: true,
      username: res.user.sub,
      role: res.user.role,
    })
  }, [])

  const logout = useCallback(() => {
    setAuthToken('')
    setMe((prev) => ({ ...prev, authenticated: !prev.auth_enabled }))
  }, [])

  return (
    <AuthContext.Provider value={{ loading, me, reload, login, logout }}>
      {children}
    </AuthContext.Provider>
  )
}

export const useAuth = () => useContext(AuthContext)
