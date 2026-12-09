import { useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { KeyRound, Plus, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import { api } from '@/lib/api'
import { useAuth } from '@/app/auth'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { HelpTip } from '@/shared/help-tip'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { Badge } from '@/components/ui/badge'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle, DialogTrigger } from '@/components/ui/dialog'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'

export default function ProjectsPage() {
  const qc = useQueryClient()
  const { can } = useAuth()
  const canCreate = can('post/api/v1/projects')
  const canDelete = can('delete/api/v1/projects/{id}')
  const { data: projects = [] } = useQuery({ queryKey: ['projects'], queryFn: api.listProjects })
  const { data: frameworks = [] } = useQuery({ queryKey: ['frameworks'], queryFn: api.listFrameworks })
  const { data: credentials = [] } = useQuery({
    queryKey: ['git-credentials'],
    queryFn: api.listGitCredentials,
    enabled: can('get/api/v1/git-credentials'),
  })

  const [open, setOpen] = useState(false)
  const [name, setName] = useState('')
  const [description, setDescription] = useState('')
  const [repository, setRepository] = useState('')
  const [frameworkName, setFrameworkName] = useState('')
  const [supportDistributed, setSupportDistributed] = useState(false)
  const [machineCodes, setMachineCodes] = useState('')
  const [gitCredentialId, setGitCredentialId] = useState('none')

  const selectedFw = useMemo(() => frameworks.find((f) => f.name === frameworkName), [frameworks, frameworkName])
  const fwCanDist = Boolean(
    selectedFw?.capabilities.case_queue_distributed || selectedFw?.capabilities.custom_coordinator,
  )

  const createMutation = useMutation({
    mutationFn: () =>
      api.createProject({
        name: name.trim(),
        description: description.trim(),
        repository: repository.trim(),
        framework_name: frameworkName,
        support_distributed: fwCanDist && supportDistributed,
        machine_codes: machineCodes
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean),
        git_credential_id: gitCredentialId === 'none' ? undefined : gitCredentialId,
      }),
    onSuccess: () => {
      toast.success('项目创建成功')
      setOpen(false)
      setName('')
      setDescription('')
      setRepository('')
      void qc.invalidateQueries({ queryKey: ['projects'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api.deleteProject(id),
    onSuccess: () => {
      toast.success('项目已删除')
      void qc.invalidateQueries({ queryKey: ['projects'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const credName = (id?: string) => (id ? credentials.find((c) => c.id === id)?.name || id : '-')

  return (
    <div className="mx-auto max-w-7xl space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">项目管理</h1>
        <Dialog open={open} onOpenChange={setOpen}>
          {canCreate && (
            <DialogTrigger asChild>
              <Button>
                <Plus className="mr-1.5 size-4" /> 新建项目
              </Button>
            </DialogTrigger>
          )}
          <DialogContent className="max-w-lg">
            <DialogHeader>
              <DialogTitle>创建测试项目</DialogTitle>
            </DialogHeader>
            <div className="space-y-3 py-2">
              <div className="space-y-1.5">
                <Label>项目名称</Label>
                <Input value={name} onChange={(e) => setName(e.target.value)} placeholder="例如：核心交易回归" />
              </div>
              <div className="space-y-1.5">
                <Label>Git 仓库地址（可选）</Label>
                <Input value={repository} onChange={(e) => setRepository(e.target.value)} placeholder="http://git.internal/qa/repo.git" />
              </div>
              <div className="grid grid-cols-2 gap-3">
                <div className="space-y-1.5">
                  <Label>绑定框架</Label>
                  <Select value={frameworkName} onValueChange={setFrameworkName}>
                    <SelectTrigger>
                      <SelectValue placeholder="选择框架" />
                    </SelectTrigger>
                    <SelectContent>
                      {frameworks.map((fw) => (
                        <SelectItem key={fw.name} value={fw.name}>
                          {fw.display_name}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
                <div className="space-y-1.5">
                  <Label className="inline-flex items-center gap-1">
                    Git 凭据
                    <HelpTip content="可显式绑定一条加密 Git 凭据；不绑定时，平台会按仓库域名自动匹配凭据库中的 host_pattern。" />
                  </Label>
                  <Select value={gitCredentialId} onValueChange={setGitCredentialId}>
                    <SelectTrigger>
                      <SelectValue placeholder="自动按域名匹配" />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="none">不显式绑定（按域名自动匹配）</SelectItem>
                      {credentials.map((c) => (
                        <SelectItem key={c.id} value={c.id}>
                          {c.name}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
              </div>
              <div className="flex items-center justify-between rounded-lg border px-3 py-2">
                <span className="inline-flex items-center gap-1.5 text-sm font-medium">
                  允许分布式并行执行
                  <HelpTip
                    content={
                      fwCanDist
                        ? '开启后允许该项目的任务指定并行机数并启用多机动态分片调度。'
                        : '当前所选测试框架未声明分布式能力，需先在框架管理中开启对应能力。'
                    }
                  />
                </span>
                <Switch
                  checked={fwCanDist && supportDistributed}
                  disabled={!fwCanDist}
                  onCheckedChange={setSupportDistributed}
                />
              </div>
              <div className="space-y-1.5">
                <Label className="inline-flex items-center gap-1">
                  限定机器池
                  <HelpTip content="填写允许运行本项目的机器码（英文逗号分隔），留空则允许调度到全资源池任意空闲机。" />
                </Label>
                <Input value={machineCodes} onChange={(e) => setMachineCodes(e.target.value)} placeholder="worker-1,worker-2" />
              </div>
              <div className="space-y-1.5">
                <Label>项目描述</Label>
                <Input value={description} onChange={(e) => setDescription(e.target.value)} />
              </div>
            </div>
            <DialogFooter>
              <Button variant="outline" onClick={() => setOpen(false)}>
                取消
              </Button>
              <Button onClick={() => createMutation.mutate()} disabled={createMutation.isPending}>
                创建项目
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      </div>

      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="text-base">项目列表（{projects.length}）</CardTitle>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>项目名称</TableHead>
                <TableHead>测试框架</TableHead>
                <TableHead>分布式 / 机器池</TableHead>
                <TableHead>Git 凭据</TableHead>
                <TableHead className="text-right">操作</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {projects.map((p) => (
                <TableRow key={p.id}>
                  <TableCell>
                    <div className="font-medium">{p.name}</div>
                    <div className="font-mono text-xs text-muted-foreground">{p.repository || p.description || '-'}</div>
                  </TableCell>
                  <TableCell>
                    <Badge variant="secondary">{p.framework_name}</Badge>
                  </TableCell>
                  <TableCell>
                    <div className="flex flex-wrap items-center gap-1.5">
                      <Badge variant={p.support_distributed ? 'default' : 'outline'}>
                        {p.support_distributed ? '分布式' : '单机'}
                      </Badge>
                      <span className="text-xs text-muted-foreground">
                        {p.machine_codes?.length ? p.machine_codes.join(', ') : '全资源池'}
                      </span>
                    </div>
                  </TableCell>
                  <TableCell>
                    <span className="inline-flex items-center gap-1 text-xs text-muted-foreground">
                      <KeyRound className="size-3" /> {credName(p.git_credential_id)}
                    </span>
                  </TableCell>
                  <TableCell className="text-right">
                    {canDelete && (
                      <Button
                        size="icon"
                        variant="ghost"
                        className="text-destructive hover:text-destructive"
                        onClick={() => deleteMutation.mutate(p.id)}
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
    </div>
  )
}
