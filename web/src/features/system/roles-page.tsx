import { useEffect, useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Pencil, Plus, RefreshCw, ShieldCheck, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime } from '@/lib/api'
import { useAuth } from '@/app/auth'
import type { RBACAPIRoute, RBACMenuItem, RBACRole } from '@/lib/types'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Badge } from '@/components/ui/badge'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Sheet, SheetContent, SheetFooter, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { HelpTip } from '@/shared/help-tip'

const METHOD_BADGE: Record<string, string> = {
  GET: 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-300 border-emerald-500/30',
  POST: 'bg-blue-500/10 text-blue-700 dark:text-blue-300 border-blue-500/30',
  PUT: 'bg-amber-500/10 text-amber-700 dark:text-amber-300 border-amber-500/30',
  PATCH: 'bg-amber-500/10 text-amber-700 dark:text-amber-300 border-amber-500/30',
  DELETE: 'bg-red-500/10 text-red-700 dark:text-red-300 border-red-500/30',
}

const apiKeyOf = (a: RBACAPIRoute) => `${a.method.toUpperCase()} ${a.path}`

function RoleAuthorizationDrawer({
  role,
  onClose,
}: {
  role: RBACRole | null
  onClose: () => void
}) {
  const qc = useQueryClient()
  const { reload } = useAuth()

  const { data: grant, isPending } = useQuery({
    queryKey: ['rbac-role-perms', role?.id],
    queryFn: () => api.getRBACRolePermissions(role!.id),
    enabled: Boolean(role),
  })
  const { data: menus = [] } = useQuery({
    queryKey: ['rbac-menus'],
    queryFn: api.listRBACMenus,
    enabled: Boolean(role),
  })
  const { data: apis = [] } = useQuery({
    queryKey: ['rbac-apis'],
    queryFn: api.listRBACAPIs,
    enabled: Boolean(role),
  })

  const [selectedMenus, setSelectedMenus] = useState<string[]>([])
  const [selectedAPIs, setSelectedAPIs] = useState<string[]>([])
  const [apiSearch, setApiSearch] = useState('')

  useEffect(() => {
    if (grant) {
      setSelectedMenus(grant.menu_keys || [])
      setSelectedAPIs(grant.api_keys || [])
    }
  }, [grant])

  const groupedMenus = useMemo(() => {
    const map = new Map<string, RBACMenuItem[]>()
    for (const m of menus) {
      const list = map.get(m.group) || []
      list.push(m)
      map.set(m.group, list)
    }
    return Array.from(map.entries())
  }, [menus])

  const filteredAPIs = useMemo(() => {
    const q = apiSearch.trim().toLowerCase()
    if (!q) return apis
    return apis.filter((a) => `${a.method} ${a.path} ${a.summary} ${a.tags}`.toLowerCase().includes(q))
  }, [apis, apiSearch])

  const groupedAPIs = useMemo(() => {
    const map = new Map<string, RBACAPIRoute[]>()
    for (const a of filteredAPIs) {
      const tag = a.tags || '未分类'
      const list = map.get(tag) || []
      list.push(a)
      map.set(tag, list)
    }
    return Array.from(map.entries())
  }, [filteredAPIs])

  const toggleMenuKeys = (keys: string[], checked: boolean) => {
    setSelectedMenus((prev) =>
      checked ? Array.from(new Set([...prev, ...keys])) : prev.filter((k) => !keys.includes(k)),
    )
  }

  const toggleAPIKeys = (keys: string[], checked: boolean) => {
    setSelectedAPIs((prev) =>
      checked ? Array.from(new Set([...prev, ...keys])) : prev.filter((k) => !keys.includes(k)),
    )
  }

  const saveMutation = useMutation({
    mutationFn: () =>
      api.setRBACRolePermissions(role!.id, {
        menu_keys: selectedMenus,
        api_keys: selectedAPIs,
      }),
    onSuccess: async () => {
      toast.success('角色授权已持久化至 Casbin 策略并即时生效')
      void qc.invalidateQueries({ queryKey: ['rbac-roles'] })
      void qc.invalidateQueries({ queryKey: ['rbac-role-perms', role?.id] })
      await reload()
      onClose()
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const allMenuKeys = menus.map((m) => m.key)
  const filteredAPIKeys = filteredAPIs.map(apiKeyOf)

  return (
    <Sheet open={Boolean(role)} onOpenChange={(o) => !o && onClose()}>
      <SheetContent className="flex w-full flex-col sm:max-w-2xl">
        <SheetHeader>
          <SheetTitle className="flex items-center gap-1.5">
            {role?.name} · 角色授权
            <HelpTip content="菜单权限控制左侧导航可见性与路由访问；接口权限由 Casbin (keyMatch3) 实时校验每个 REST 接口与路径参数，保存后立即生效。" />
          </SheetTitle>
        </SheetHeader>

        {isPending ? (
          <div className="flex flex-1 items-center justify-center text-sm text-muted-foreground">正在加载权限清单...</div>
        ) : (
          <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
            <Tabs defaultValue="menus" className="flex min-h-0 flex-1 flex-col">
              <TabsList className="grid w-full grid-cols-2">
                <TabsTrigger value="menus">菜单权限 ({selectedMenus.length}/{menus.length})</TabsTrigger>
                <TabsTrigger value="apis">接口权限 ({selectedAPIs.length}/{apis.length})</TabsTrigger>
              </TabsList>

              <TabsContent value="menus" className="mt-3 flex-1 space-y-3 overflow-y-auto pr-1">
                <label className="flex cursor-pointer items-center gap-2.5 border-b pb-2.5 text-sm font-medium">
                  <Checkbox
                    checked={
                      allMenuKeys.length > 0 && allMenuKeys.every((k) => selectedMenus.includes(k))
                        ? true
                        : selectedMenus.length > 0
                          ? 'indeterminate'
                          : false
                    }
                    onCheckedChange={(v) => toggleMenuKeys(allMenuKeys, Boolean(v))}
                  />
                  全部菜单
                </label>

                {groupedMenus.map(([group, items]) => {
                  const keys = items.map((i) => i.key)
                  const all = keys.every((k) => selectedMenus.includes(k))
                  const some = keys.some((k) => selectedMenus.includes(k))
                  return (
                    <div key={group} className="rounded-lg border p-3">
                      <label className="mb-2 flex cursor-pointer items-center gap-2.5 text-sm font-medium">
                        <Checkbox
                          checked={all ? true : some ? 'indeterminate' : false}
                          onCheckedChange={(v) => toggleMenuKeys(keys, Boolean(v))}
                        />
                        {group}
                      </label>
                      <div className="grid gap-2 pl-6 sm:grid-cols-2">
                        {items.map((m) => (
                          <label key={m.key} className="flex cursor-pointer items-center gap-2 text-sm">
                            <Checkbox
                              checked={selectedMenus.includes(m.key)}
                              onCheckedChange={(v) => toggleMenuKeys([m.key], Boolean(v))}
                            />
                            <span>{m.name}</span>
                            <span className="font-mono text-[11px] text-muted-foreground">{m.key}</span>
                          </label>
                        ))}
                      </div>
                    </div>
                  )
                })}
              </TabsContent>

              <TabsContent value="apis" className="mt-3 flex min-h-0 flex-1 flex-col gap-3">
                <div className="flex items-center gap-2">
                  <Input
                    aria-label="搜索接口权限"
                    placeholder="搜索路径、方法、模块或说明..."
                    value={apiSearch}
                    onChange={(e) => setApiSearch(e.target.value)}
                  />
                  <label className="flex shrink-0 cursor-pointer items-center gap-2 text-xs">
                    <Checkbox
                      checked={
                        filteredAPIKeys.length > 0 && filteredAPIKeys.every((k) => selectedAPIs.includes(k))
                          ? true
                          : filteredAPIKeys.some((k) => selectedAPIs.includes(k))
                            ? 'indeterminate'
                            : false
                      }
                      onCheckedChange={(v) => toggleAPIKeys(filteredAPIKeys, Boolean(v))}
                    />
                    全选当前 ({filteredAPIKeys.length})
                  </label>
                </div>

                <div className="flex-1 space-y-3 overflow-y-auto pr-1">
                  {groupedAPIs.map(([tag, items]) => {
                    const keys = items.map(apiKeyOf)
                    const all = keys.every((k) => selectedAPIs.includes(k))
                    const some = keys.some((k) => selectedAPIs.includes(k))
                    return (
                      <div key={tag} className="rounded-lg border">
                        <label className="flex cursor-pointer items-center gap-2.5 border-b bg-muted/40 px-3 py-2 text-xs font-medium">
                          <Checkbox
                            checked={all ? true : some ? 'indeterminate' : false}
                            onCheckedChange={(v) => toggleAPIKeys(keys, Boolean(v))}
                          />
                          <span>{tag}</span>
                          <span className="ml-auto text-muted-foreground">
                            {keys.filter((k) => selectedAPIs.includes(k)).length}/{keys.length}
                          </span>
                        </label>
                        <div className="divide-y">
                          {items.map((a) => {
                            const key = apiKeyOf(a)
                            return (
                              <label
                                key={key}
                                className="flex cursor-pointer items-start gap-2.5 px-3 py-2 hover:bg-muted/30"
                              >
                                <Checkbox
                                  className="mt-0.5"
                                  checked={selectedAPIs.includes(key)}
                                  onCheckedChange={(v) => toggleAPIKeys([key], Boolean(v))}
                                />
                                <div className="min-w-0 flex-1">
                                  <div className="flex flex-wrap items-center gap-1.5">
                                    <Badge
                                      variant="outline"
                                      className={`px-1.5 py-0 font-mono text-[10px] ${METHOD_BADGE[a.method] || ''}`}
                                    >
                                      {a.method}
                                    </Badge>
                                    <span className="break-all font-mono text-xs">{a.path}</span>
                                  </div>
                                  <div className="mt-0.5 text-xs text-muted-foreground">{a.summary}</div>
                                </div>
                              </label>
                            )
                          })}
                        </div>
                      </div>
                    )
                  })}
                </div>
              </TabsContent>
            </Tabs>
          </div>
        )}

        <SheetFooter className="-mx-6 -mb-6 border-t px-6 py-4">
          <Button variant="outline" onClick={onClose}>
            取消
          </Button>
          <Button onClick={() => saveMutation.mutate()} disabled={saveMutation.isPending || isPending}>
            {saveMutation.isPending ? '保存中...' : '保存授权'}
          </Button>
        </SheetFooter>
      </SheetContent>
    </Sheet>
  )
}

export default function RolesPage() {
  const qc = useQueryClient()
  const { can } = useAuth()
  const canCreate = can('post/api/v1/rbac/roles')
  const canUpdate = can('put/api/v1/rbac/roles/{id}')
  const canDelete = can('delete/api/v1/rbac/roles/{id}')
  const canAuthorize = can('put/api/v1/rbac/roles/{id}/permissions')
  const canSyncAPIs = can('post/api/v1/rbac/apis/sync')

  const { data: roles = [] } = useQuery({ queryKey: ['rbac-roles'], queryFn: api.listRBACRoles })

  const [dialogOpen, setDialogOpen] = useState(false)
  const [editing, setEditing] = useState<RBACRole | null>(null)
  const [code, setCode] = useState('')
  const [name, setName] = useState('')
  const [description, setDescription] = useState('')
  const [authRole, setAuthRole] = useState<RBACRole | null>(null)

  const openCreate = () => {
    setEditing(null)
    setCode('')
    setName('')
    setDescription('')
    setDialogOpen(true)
  }

  const openEdit = (r: RBACRole) => {
    setEditing(r)
    setCode(r.code)
    setName(r.name)
    setDescription(r.description || '')
    setDialogOpen(true)
  }

  const saveMutation = useMutation({
    mutationFn: () =>
      editing
        ? api.updateRBACRole(editing.id, { name: name.trim(), description: description.trim() })
        : api.createRBACRole({ code: code.trim(), name: name.trim(), description: description.trim() }),
    onSuccess: () => {
      toast.success(editing ? '角色已更新' : '角色创建成功')
      setDialogOpen(false)
      void qc.invalidateQueries({ queryKey: ['rbac-roles'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api.deleteRBACRole(id),
    onSuccess: () => {
      toast.success('角色已删除')
      void qc.invalidateQueries({ queryKey: ['rbac-roles'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const syncMutation = useMutation({
    mutationFn: api.syncRBACAPIs,
    onSuccess: (res) => {
      toast.success(`已同步 ${res.synced} 个受控接口`)
      void qc.invalidateQueries({ queryKey: ['rbac-apis'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">角色与权限</h1>
        <div className="flex items-center gap-2">
          {canSyncAPIs && (
            <div className="inline-flex items-center gap-1">
              <Button variant="outline" onClick={() => syncMutation.mutate()} disabled={syncMutation.isPending}>
                <RefreshCw className={`mr-1.5 size-4 ${syncMutation.isPending ? 'animate-spin' : ''}`} />
                同步接口清单
              </Button>
              <HelpTip content="自动扫描后端 OpenAPI 3.1 与流式代理路由并更新受控接口目录，平台版本升级后可一键刷新。" />
            </div>
          )}
          {canCreate && (
            <Button onClick={openCreate}>
              <Plus className="mr-1.5 size-4" /> 新建角色
            </Button>
          )}
        </div>
      </div>

      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="text-base">角色列表（{roles.length}）</CardTitle>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>角色名称</TableHead>
                <TableHead>说明</TableHead>
                <TableHead>绑定用户</TableHead>
                <TableHead>授权规模</TableHead>
                <TableHead>创建时间</TableHead>
                <TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {roles.map((r) => (
                <TableRow key={r.id}>
                  <TableCell>
                    <div className="flex items-center gap-2 font-medium">
                      {r.name}
                      {r.is_builtin && (
                        <Badge variant="secondary" className="text-[11px]">
                          内置
                        </Badge>
                      )}
                    </div>
                    <div className="font-mono text-xs text-muted-foreground">{r.code}</div>
                  </TableCell>
                  <TableCell className="text-sm text-muted-foreground">{r.description || '-'}</TableCell>
                  <TableCell className="tabular-nums text-sm">{r.user_count ?? 0}</TableCell>
                  <TableCell>
                    <div className="flex flex-wrap gap-1.5">
                      <Badge variant="outline">菜单 {r.menu_count ?? 0}</Badge>
                      <Badge variant="outline">接口 {r.api_count ?? 0}</Badge>
                    </div>
                  </TableCell>
                  <TableCell className="text-xs text-muted-foreground">{formatTime(r.created_at)}</TableCell>
                  <TableCell className="text-right">
                    <div className="flex items-center justify-end gap-1">
                      {canAuthorize && (
                        <Button size="sm" variant="outline" onClick={() => setAuthRole(r)}>
                          <ShieldCheck className="mr-1 size-3.5" /> 角色授权
                        </Button>
                      )}
                      {canUpdate && (
                        <Button size="icon" variant="ghost" title="编辑角色" onClick={() => openEdit(r)}>
                          <Pencil className="size-4" />
                        </Button>
                      )}
                      {canDelete && !r.is_builtin && (
                        <Button
                          size="icon"
                          variant="ghost"
                          className="text-destructive hover:text-destructive"
                          title="删除角色"
                          onClick={() => deleteMutation.mutate(r.id)}
                        >
                          <Trash2 className="size-4" />
                        </Button>
                      )}
                    </div>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </CardContent>
      </Card>

      <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{editing ? `编辑角色 · ${editing.name}` : '新建角色'}</DialogTitle>
          </DialogHeader>
          <div className="space-y-3 py-2">
            <div className="space-y-1.5">
              <Label>角色标识 (code)</Label>
              <Input
                value={code}
                disabled={Boolean(editing)}
                onChange={(e) => setCode(e.target.value)}
                placeholder="如：qa_lead"
              />
            </div>
            <div className="space-y-1.5">
              <Label>角色名称</Label>
              <Input value={name} onChange={(e) => setName(e.target.value)} placeholder="如：测试负责人" />
            </div>
            <div className="space-y-1.5">
              <Label>说明</Label>
              <Input
                value={description}
                onChange={(e) => setDescription(e.target.value)}
                placeholder="角色职责说明（可选）"
              />
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setDialogOpen(false)}>
              取消
            </Button>
            <Button onClick={() => saveMutation.mutate()} disabled={saveMutation.isPending}>
              {saveMutation.isPending ? '保存中...' : '保存'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <RoleAuthorizationDrawer role={authRole} onClose={() => setAuthRole(null)} />
    </div>
  )
}
