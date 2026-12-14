import { useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { KeyRound, Pencil, Plus, ShieldAlert, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime } from '@/lib/api'
import { useAuth } from '@/app/auth'
import type { RBACUser } from '@/lib/types'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Badge } from '@/components/ui/badge'
import { Switch } from '@/components/ui/switch'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Sheet, SheetContent, SheetFooter, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { HelpTip } from '@/shared/help-tip'
import { StatusBadge } from '@/shared/status-badge'

export default function UsersPage() {
  const qc = useQueryClient()
  const { can, me, reload } = useAuth()
  const canCreate = can('post/api/v1/rbac/users')
  const canUpdate = can('put/api/v1/rbac/users/{id}')
  const canResetPwd = can('post/api/v1/rbac/users/{id}/reset-password')
  const canDelete = can('delete/api/v1/rbac/users/{id}')

  const { data: users = [] } = useQuery({ queryKey: ['rbac-users'], queryFn: api.listRBACUsers })
  const { data: roles = [] } = useQuery({ queryKey: ['rbac-roles'], queryFn: api.listRBACRoles })

  const [search, setSearch] = useState('')
  const [sheetOpen, setSheetOpen] = useState(false)
  const [editing, setEditing] = useState<RBACUser | null>(null)
  const [username, setUsername] = useState('')
  const [displayName, setDisplayName] = useState('')
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [isActive, setIsActive] = useState(true)
  const [isSuperuser, setIsSuperuser] = useState(false)
  const [roleIds, setRoleIds] = useState<string[]>([])

  const [resetTarget, setResetTarget] = useState<RBACUser | null>(null)
  const [resetPwd, setResetPwd] = useState('123456')

  const openCreate = () => {
    setEditing(null)
    setUsername('')
    setDisplayName('')
    setEmail('')
    setPassword('')
    setIsActive(true)
    setIsSuperuser(false)
    const viewer = roles.find((r) => r.code === 'viewer')
    setRoleIds(viewer ? [viewer.id] : [])
    setSheetOpen(true)
  }

  const openEdit = (u: RBACUser) => {
    setEditing(u)
    setUsername(u.username)
    setDisplayName(u.display_name || '')
    setEmail(u.email || '')
    setPassword('')
    setIsActive(u.is_active)
    setIsSuperuser(u.is_superuser)
    setRoleIds((u.roles || []).map((r) => r.id))
    setSheetOpen(true)
  }

  const toggleRole = (rid: string, checked: boolean) => {
    setRoleIds((prev) => (checked ? Array.from(new Set([...prev, rid])) : prev.filter((id) => id !== rid)))
  }

  const saveMutation = useMutation({
    mutationFn: async () => {
      if (editing) {
        return api.updateRBACUser(editing.id, {
          display_name: displayName.trim(),
          email: email.trim(),
          is_active: isActive,
          is_superuser: isSuperuser,
          role_ids: roleIds,
        })
      }
      if (!username.trim() || password.length < 6) {
        throw new Error('请填写用户名及至少 6 位初始密码')
      }
      return api.createRBACUser({
        username: username.trim(),
        display_name: displayName.trim(),
        email: email.trim(),
        password,
        is_active: isActive,
        is_superuser: isSuperuser,
        role_ids: roleIds,
      })
    },
    onSuccess: async () => {
      toast.success(editing ? '用户信息已更新' : '用户创建成功')
      setSheetOpen(false)
      void qc.invalidateQueries({ queryKey: ['rbac-users'] })
      void qc.invalidateQueries({ queryKey: ['rbac-roles'] })
      if (editing && editing.id === me.user?.id) {
        await reload()
      }
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const resetMutation = useMutation({
    mutationFn: async () => {
      if (!resetTarget) return
      if (resetPwd.length < 6) throw new Error('新密码至少 6 位')
      return api.resetRBACUserPassword(resetTarget.id, resetPwd)
    },
    onSuccess: () => {
      toast.success('用户密码已重置')
      setResetTarget(null)
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api.deleteRBACUser(id),
    onSuccess: () => {
      toast.success('用户已删除')
      void qc.invalidateQueries({ queryKey: ['rbac-users'] })
      void qc.invalidateQueries({ queryKey: ['rbac-roles'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase()
    if (!q) return users
    return users.filter(
      (u) =>
        u.username.toLowerCase().includes(q) ||
        (u.display_name || '').toLowerCase().includes(q) ||
        (u.email || '').toLowerCase().includes(q),
    )
  }, [users, search])

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">用户管理</h1>
        <div className="flex items-center gap-2">
          <Input
            placeholder="搜索用户名 / 姓名 / 邮箱..."
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            className="w-64"
          />
          {canCreate && (
            <Button onClick={openCreate}>
              <Plus className="mr-1.5 size-4" /> 新建用户
            </Button>
          )}
        </div>
      </div>

      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="text-base">用户列表（{filtered.length}）</CardTitle>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>账号</TableHead>
                <TableHead>绑定角色</TableHead>
                <TableHead>状态</TableHead>
                <TableHead>超级管理员</TableHead>
                <TableHead>最近登录</TableHead>
                <TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {filtered.map((u) => (
                <TableRow key={u.id}>
                  <TableCell>
                    <div className="font-medium">
                      {u.display_name || u.username}
                      <span className="ml-2 font-mono text-xs text-muted-foreground">@{u.username}</span>
                    </div>
                    <div className="text-xs text-muted-foreground">{u.email || '-'}</div>
                  </TableCell>
                  <TableCell>
                    <div className="flex flex-wrap gap-1">
                      {(u.roles || []).length > 0 ? (
                        u.roles!.map((r) => (
                          <Badge key={r.id} variant="secondary" className="text-xs">
                            {r.name}
                          </Badge>
                        ))
                      ) : (
                        <span className="text-xs text-muted-foreground">未分配</span>
                      )}
                    </div>
                  </TableCell>
                  <TableCell>
                    <StatusBadge value={u.is_active ? 'online' : 'offline'} />
                  </TableCell>
                  <TableCell>
                    {u.is_superuser ? (
                      <Badge variant="default" className="gap-1">
                        <ShieldAlert className="size-3" /> 超管
                      </Badge>
                    ) : (
                      <span className="text-xs text-muted-foreground">否</span>
                    )}
                  </TableCell>
                  <TableCell className="text-xs text-muted-foreground">{formatTime(u.last_login_at)}</TableCell>
                  <TableCell className="text-right">
                    <div className="flex items-center justify-end gap-1">
                      {canUpdate && (
                        <Button size="icon" variant="ghost" title="编辑用户与角色" onClick={() => openEdit(u)}>
                          <Pencil className="size-4" />
                        </Button>
                      )}
                      {canResetPwd && (
                        <Button
                          size="icon"
                          variant="ghost"
                          title="重置密码"
                          onClick={() => {
                            setResetTarget(u)
                            setResetPwd('123456')
                          }}
                        >
                          <KeyRound className="size-4" />
                        </Button>
                      )}
                      {canDelete && (
                        <Button
                          size="icon"
                          variant="ghost"
                          className="text-destructive hover:text-destructive"
                          title="删除用户"
                          onClick={() => deleteMutation.mutate(u.id)}
                        >
                          <Trash2 className="size-4" />
                        </Button>
                      )}
                    </div>
                  </TableCell>
                </TableRow>
              ))}
              {filtered.length === 0 && (
                <TableRow>
                  <TableCell colSpan={6} className="py-10 text-center text-sm text-muted-foreground">
                    暂无匹配的用户
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        </CardContent>
      </Card>

      <Sheet open={sheetOpen} onOpenChange={setSheetOpen}>
        <SheetContent className="flex w-full flex-col sm:max-w-lg">
          <SheetHeader>
            <SheetTitle>{editing ? `编辑用户 · ${editing.username}` : '新建用户'}</SheetTitle>
          </SheetHeader>
          <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-0.5 py-1">
            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>用户名</Label>
                <Input
                  value={username}
                  disabled={Boolean(editing)}
                  onChange={(e) => setUsername(e.target.value)}
                  placeholder="如：zhangsan"
                />
              </div>
              <div className="space-y-1.5">
                <Label>显示名称</Label>
                <Input
                  value={displayName}
                  onChange={(e) => setDisplayName(e.target.value)}
                  placeholder="如：张三"
                />
              </div>
            </div>

            <div className="space-y-1.5">
              <Label>邮箱</Label>
              <Input
                type="email"
                value={email}
                onChange={(e) => setEmail(e.target.value)}
                placeholder="zhangsan@company.com"
              />
            </div>

            {!editing && (
              <div className="space-y-1.5">
                <Label>初始密码</Label>
                <Input
                  type="password"
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  placeholder="至少 6 位密码"
                />
              </div>
            )}

            <div className="space-y-2">
              <Label className="inline-flex items-center gap-1">
                分配角色
                <HelpTip content="支持多角色绑定，用户实际生效的菜单和接口权限取所绑全部角色的并集（由 Casbin 实时计算）。" />
              </Label>
              <div className="space-y-2 rounded-lg border p-3">
                {roles.map((r) => (
                  <label key={r.id} className="flex cursor-pointer items-start gap-2.5 text-sm">
                    <Checkbox
                      className="mt-0.5"
                      checked={roleIds.includes(r.id)}
                      onCheckedChange={(v) => toggleRole(r.id, Boolean(v))}
                    />
                    <div className="min-w-0">
                      <div className="flex items-center gap-1.5 font-medium">
                        {r.name}
                        <span className="font-mono text-xs text-muted-foreground">({r.code})</span>
                      </div>
                      {r.description && <div className="text-xs text-muted-foreground">{r.description}</div>}
                    </div>
                  </label>
                ))}
              </div>
            </div>

            <div className="flex items-center justify-between rounded-lg border px-3 py-2.5">
              <span className="text-sm font-medium">启用账号</span>
              <Switch checked={isActive} onCheckedChange={setIsActive} />
            </div>

            <div className="flex items-center justify-between rounded-lg border px-3 py-2.5">
              <span className="inline-flex items-center gap-1.5 text-sm font-medium">
                超级管理员
                <HelpTip content="超级管理员默认拥有全部页面菜单和接口的最高权限，不受角色授权限制；系统至少需保留一名启用的超管。" />
              </span>
              <Switch checked={isSuperuser} onCheckedChange={setIsSuperuser} />
            </div>
          </div>
          <SheetFooter className="-mx-6 -mb-6 border-t px-6 py-4">
            <Button variant="outline" onClick={() => setSheetOpen(false)}>
              取消
            </Button>
            <Button onClick={() => saveMutation.mutate()} disabled={saveMutation.isPending}>
              {saveMutation.isPending ? '保存中...' : '保存'}
            </Button>
          </SheetFooter>
        </SheetContent>
      </Sheet>

      <Dialog open={Boolean(resetTarget)} onOpenChange={(o) => !o && setResetTarget(null)}>
        <DialogContent className="sm:max-w-sm">
          <DialogHeader>
            <DialogTitle>重置密码 · {resetTarget?.username}</DialogTitle>
          </DialogHeader>
          <div className="space-y-2 py-2">
            <Label htmlFor="reset-pwd-input">新密码</Label>
            <Input
              id="reset-pwd-input"
              type="password"
              value={resetPwd}
              onChange={(e) => setResetPwd(e.target.value)}
              placeholder="至少 6 位"
            />
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setResetTarget(null)}>
              取消
            </Button>
            <Button onClick={() => resetMutation.mutate()} disabled={resetMutation.isPending}>
              确认重置
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
