import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Bell, KeyRound, Plus, Send, ShieldCheck, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { api, formatTime } from '@/lib/api'
import { useAuth } from '@/app/auth'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { HelpTip } from '@/shared/help-tip'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Badge } from '@/components/ui/badge'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'

export default function SettingsPage() {
  const qc = useQueryClient()
  const { me, can } = useAuth()
  const canCreateCred = can('post/api/v1/git-credentials')
  const canDeleteCred = can('delete/api/v1/git-credentials/{id}')
  const canCreateHook = can('post/api/v1/webhooks')
  const canTestHook = can('post/api/v1/webhooks/{id}/test')
  const canDeleteHook = can('delete/api/v1/webhooks/{id}')

  const { data: creds = [] } = useQuery({
    queryKey: ['git-credentials'],
    queryFn: api.listGitCredentials,
    enabled: can('get/api/v1/git-credentials'),
  })
  const { data: hooks = [] } = useQuery({
    queryKey: ['webhooks'],
    queryFn: api.listWebhooks,
    enabled: can('get/api/v1/webhooks'),
  })

  // Git 凭据表单
  const [credName, setCredName] = useState('')
  const [hostPattern, setHostPattern] = useState('')
  const [credUser, setCredUser] = useState('')
  const [credSecret, setCredSecret] = useState('')

  // Webhook 表单
  const [hookName, setHookName] = useState('')
  const [hookChannel, setHookChannel] = useState('feishu')
  const [hookUrl, setHookUrl] = useState('')
  const [hookSecret, setHookSecret] = useState('')
  const [hookEvents, setHookEvents] = useState('failed,error,completed')

  const createCred = useMutation({
    mutationFn: () =>
      api.createGitCredential({
        name: credName.trim(),
        host_pattern: hostPattern.trim(),
        auth_type: 'token',
        username: credUser.trim(),
        secret: credSecret,
      }),
    onSuccess: () => {
      toast.success('Git 凭据已 AES-256-GCM 加密保存')
      setCredName('')
      setHostPattern('')
      setCredUser('')
      setCredSecret('')
      void qc.invalidateQueries({ queryKey: ['git-credentials'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteCred = useMutation({
    mutationFn: (id: string) => api.deleteGitCredential(id),
    onSuccess: () => {
      toast.success('Git 凭据已删除')
      void qc.invalidateQueries({ queryKey: ['git-credentials'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const createHook = useMutation({
    mutationFn: () =>
      api.createWebhook({
        name: hookName.trim(),
        channel: hookChannel,
        url: hookUrl.trim(),
        secret: hookSecret.trim() || undefined,
        events: hookEvents
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean),
        is_active: true,
      }),
    onSuccess: () => {
      toast.success('终态通知 Webhook 已保存')
      setHookName('')
      setHookUrl('')
      setHookSecret('')
      void qc.invalidateQueries({ queryKey: ['webhooks'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteHook = useMutation({
    mutationFn: (id: string) => api.deleteWebhook(id),
    onSuccess: () => {
      toast.success('通知配置已删除')
      void qc.invalidateQueries({ queryKey: ['webhooks'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const testHook = useMutation({
    mutationFn: (id: string) => api.testWebhook(id),
    onSuccess: () => toast.success('测试通知发送成功'),
    onError: (e: Error) => toast.error(e.message),
  })

  return (
    <div className="mx-auto max-w-6xl space-y-5">
      <h1 className="text-2xl font-semibold tracking-tight">凭据与通知</h1>

      <Tabs defaultValue="git">
        <TabsList>
          <TabsTrigger value="git" className="gap-1.5">
            <KeyRound className="size-3.5" /> Git 凭据 ({creds.length})
          </TabsTrigger>
          <TabsTrigger value="webhooks" className="gap-1.5">
            <Bell className="size-3.5" /> 终态通知 Webhook ({hooks.length})
          </TabsTrigger>
          <TabsTrigger value="security" className="gap-1.5">
            <ShieldCheck className="size-3.5" /> 鉴权与托管策略
          </TabsTrigger>
        </TabsList>

        <TabsContent value="git" className="mt-4 space-y-4">
          {canCreateCred && (
            <Card>
              <CardHeader className="pb-3">
                <CardTitle className="flex items-center gap-1.5 text-base">
                  新增 Git 凭据
                  <HelpTip content="服务端使用 AES-256-GCM 加密存储密钥，接口永不回传明文，仅在向 PZAgent 派发拉代码指令时按需解密注入。" />
                </CardTitle>
              </CardHeader>
              <CardContent className="grid gap-3 md:grid-cols-5">
                <Input value={credName} onChange={(e) => setCredName(e.target.value)} placeholder="凭据名称" />
                <Input value={hostPattern} onChange={(e) => setHostPattern(e.target.value)} placeholder="域名如 git.internal" />
                <Input value={credUser} onChange={(e) => setCredUser(e.target.value)} placeholder="用户名 (可选)" />
                <Input
                  type="password"
                  value={credSecret}
                  onChange={(e) => setCredSecret(e.target.value)}
                  placeholder="Access Token / 密码"
                />
                <Button onClick={() => createCred.mutate()} disabled={createCred.isPending}>
                  <Plus className="mr-1 size-4" /> 保存凭据
                </Button>
              </CardContent>
            </Card>
          )}

          <Card>
            <CardContent className="pt-6">
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>名称</TableHead>
                    <TableHead>匹配域名</TableHead>
                    <TableHead>用户名</TableHead>
                    <TableHead>密钥状态</TableHead>
                    <TableHead>创建时间</TableHead>
                    <TableHead className="text-right">操作</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {creds.map((c) => (
                    <TableRow key={c.id}>
                      <TableCell className="font-medium">{c.name}</TableCell>
                      <TableCell className="font-mono text-xs">{c.host_pattern || '仅显式绑定'}</TableCell>
                      <TableCell className="text-xs">{c.username || 'oauth2'}</TableCell>
                      <TableCell>
                        <Badge variant="secondary">{c.has_secret ? '已 AES-GCM 加密' : '未设置'}</Badge>
                      </TableCell>
                      <TableCell className="text-xs text-muted-foreground">{formatTime(c.created_at)}</TableCell>
                      <TableCell className="text-right">
                        {canDeleteCred && (
                          <Button
                            size="icon"
                            variant="ghost"
                            className="text-destructive hover:text-destructive"
                            onClick={() => deleteCred.mutate(c.id)}
                          >
                            <Trash2 className="size-4" />
                          </Button>
                        )}
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </CardContent>
          </Card>
        </TabsContent>

        <TabsContent value="webhooks" className="mt-4 space-y-4">
          {canCreateHook && (
            <Card>
              <CardHeader className="pb-3">
                <CardTitle className="flex items-center gap-1.5 text-base">
                  新增终态通知通道
                  <HelpTip content="任务进入 completed / failed / error / cancelled / timeout 终态时自动异步推送，配置 Secret 时附带 X-TestX-Signature (HMAC-SHA256) 签名头。" />
                </CardTitle>
              </CardHeader>
              <CardContent className="grid gap-3 md:grid-cols-6">
                <Input value={hookName} onChange={(e) => setHookName(e.target.value)} placeholder="通知名称" />
                <Select value={hookChannel} onValueChange={setHookChannel}>
                  <SelectTrigger>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="feishu">飞书机器人</SelectItem>
                    <SelectItem value="dingtalk">钉钉机器人</SelectItem>
                    <SelectItem value="wecom">企业微信</SelectItem>
                    <SelectItem value="webhook">通用 Webhook</SelectItem>
                  </SelectContent>
                </Select>
                <Input
                  value={hookUrl}
                  onChange={(e) => setHookUrl(e.target.value)}
                  placeholder="https://open.feishu.cn/..."
                  className="md:col-span-2"
                />
                <Input value={hookEvents} onChange={(e) => setHookEvents(e.target.value)} placeholder="failed,error,completed" />
                <Button onClick={() => createHook.mutate()} disabled={createHook.isPending}>
                  <Plus className="mr-1 size-4" /> 添加通道
                </Button>
              </CardContent>
            </Card>
          )}

          <Card>
            <CardContent className="pt-6">
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>名称</TableHead>
                    <TableHead>通道</TableHead>
                    <TableHead>回调地址</TableHead>
                    <TableHead>订阅事件</TableHead>
                    <TableHead className="text-right">操作</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {hooks.map((h) => (
                    <TableRow key={h.id}>
                      <TableCell className="font-medium">{h.name}</TableCell>
                      <TableCell>
                        <Badge variant="outline">{h.channel}</Badge>
                      </TableCell>
                      <TableCell className="max-w-xs truncate font-mono text-xs text-muted-foreground">{h.url}</TableCell>
                      <TableCell>
                        <div className="flex flex-wrap gap-1">
                          {(h.events || []).map((ev) => (
                            <Badge key={ev} variant="secondary" className="text-[11px]">
                              {ev}
                            </Badge>
                          ))}
                        </div>
                      </TableCell>
                      <TableCell className="text-right">
                        <div className="flex items-center justify-end gap-1">
                          {canTestHook && (
                            <Button size="sm" variant="outline" onClick={() => testHook.mutate(h.id)}>
                              <Send className="mr-1 size-3" /> 测试
                            </Button>
                          )}
                          {canDeleteHook && (
                            <Button
                              size="icon"
                              variant="ghost"
                              className="text-destructive hover:text-destructive"
                              onClick={() => deleteHook.mutate(h.id)}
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
        </TabsContent>

        <TabsContent value="security" className="mt-4">
          <Card>
            <CardHeader>
              <CardTitle className="text-base">安全与存储策略状态</CardTitle>
            </CardHeader>
            <CardContent className="space-y-3 text-sm">
              <div className="flex items-center justify-between border-b pb-3">
                <span className="inline-flex items-center gap-1.5 font-medium">
                  管理面 HS256 JWT 鉴权
                  <HelpTip content="通过环境变量 TESTX_AUTH_ENABLED=true 开启后保护所有管理接口；Open Run 上报接口始终使用单任务角色 run_token 鉴权。" />
                </span>
                <Badge variant={me.auth_enabled ? 'default' : 'secondary'}>
                  {me.auth_enabled ? '已强制开启' : '开发开放模式'}
                </Badge>
              </div>
              <div className="flex items-center justify-between border-b pb-3">
                <span className="inline-flex items-center gap-1.5 font-medium">
                  托管 HTML 测试报告直出
                  <HelpTip content="框架或聚合器调用 POST /api/v1/open/runs/{task_id}/report 上传 ZIP 后自动安全解压并托管于 /reports/{task_id}/index.html，按 TTL 自动清理。" />
                </span>
                <Badge variant="outline">已启用</Badge>
              </div>
              <div className="space-y-1 text-xs text-muted-foreground">
                <Label>当前登录主体</Label>
                <div>
                  {me.username} ({me.role})
                </div>
              </div>
            </CardContent>
          </Card>
        </TabsContent>
      </Tabs>
    </div>
  )
}
