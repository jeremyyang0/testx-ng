import { useEffect, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { LoaderCircle, Plus, Save, Search, Trash2, Users } from 'lucide-react'
import { toast } from 'sonner'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { knowledgeApi } from './api'
import type { KbMemberRecord, KbRole, UserCandidateItem } from './types'

export function MemberEditor({
  members,
  loading,
  canEdit,
  hint,
  onSave,
}: {
  members: KbMemberRecord[]
  loading: boolean
  canEdit: boolean
  hint?: string
  onSave: (next: Array<{ user_id: string; username: string; display_name?: string; role: KbRole }>) => Promise<void>
}) {
  const [rows, setRows] = useState<KbMemberRecord[]>([])
  const [dirty, setDirty] = useState(false)
  const [saving, setSaving] = useState(false)
  const [keyword, setKeyword] = useState('')
  const [addRole, setAddRole] = useState<KbRole>('viewer')

  useEffect(() => {
    setRows(members)
    setDirty(false)
  }, [members])

  const candidatesQ = useQuery({
    queryKey: ['kb-user-candidates', keyword],
    queryFn: () => knowledgeApi.searchUsers(keyword),
    enabled: canEdit,
    staleTime: 20_000,
  })

  const candidates = (candidatesQ.data || []).filter((u) => !rows.some((r) => r.user_id === u.id))

  const handleAdd = (u: UserCandidateItem) => {
    setRows((prev) => [
      ...prev,
      {
        user_id: u.id,
        username: u.username,
        display_name: u.display_name || u.username,
        role: addRole,
      },
    ])
    setDirty(true)
  }

  const handleRoleChange = (userId: string, role: KbRole) => {
    setRows((prev) => prev.map((r) => (r.user_id === userId ? { ...r, role } : r)))
    setDirty(true)
  }

  const handleRemove = (userId: string) => {
    setRows((prev) => prev.filter((r) => r.user_id !== userId))
    setDirty(true)
  }

  const handleSave = async () => {
    setSaving(true)
    try {
      await onSave(
        rows.map((r) => ({
          user_id: r.user_id,
          username: r.username,
          display_name: r.display_name,
          role: r.role,
        })),
      )
      setDirty(false)
      toast.success('成员权限已保存')
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setSaving(false)
    }
  }

  return (
    <div className="flex flex-col gap-4">
      {hint && <p className="rounded-lg border bg-muted/30 px-3 py-2 text-xs text-muted-foreground">{hint}</p>}

      {canEdit && (
        <div className="flex flex-col gap-2 rounded-xl border bg-muted/20 p-3">
          <div className="flex flex-wrap items-center gap-2">
            <div className="relative min-w-52 flex-1">
              <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
              <Input
                value={keyword}
                onChange={(e) => setKeyword(e.target.value)}
                placeholder="搜索平台账号添加成员…"
                className="h-8 pl-8 text-xs"
              />
            </div>
            <Select value={addRole} onValueChange={(v) => setAddRole(v as KbRole)}>
              <SelectTrigger className="h-8 w-32 text-xs">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="viewer">只读 (viewer)</SelectItem>
                <SelectItem value="admin">管理 (admin)</SelectItem>
              </SelectContent>
            </Select>
          </div>

          {candidates.length > 0 && (
            <div className="flex flex-wrap gap-1.5 pt-1">
              {candidates.slice(0, 12).map((u) => (
                <Button
                  key={u.id}
                  type="button"
                  variant="outline"
                  size="xs"
                  className="h-7 gap-1 text-xs font-normal"
                  onClick={() => handleAdd(u)}
                >
                  <Plus className="size-3" />
                  <span>{u.display_name || u.username}</span>
                  <span className="text-[10px] text-muted-foreground">({u.username})</span>
                </Button>
              ))}
            </div>
          )}
        </div>
      )}

      <div className="rounded-xl border">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>用户</TableHead>
              <TableHead>账号</TableHead>
              <TableHead className="w-40">角色</TableHead>
              {canEdit && <TableHead className="w-20 text-right">操作</TableHead>}
            </TableRow>
          </TableHeader>
          <TableBody>
            {loading ? (
              <TableRow>
                <TableCell colSpan={canEdit ? 4 : 3} className="py-8 text-center text-xs text-muted-foreground">
                  <LoaderCircle className="mr-1.5 inline size-3.5 animate-spin" /> 加载成员列表…
                </TableCell>
              </TableRow>
            ) : rows.length === 0 ? (
              <TableRow>
                <TableCell colSpan={canEdit ? 4 : 3} className="py-8 text-center text-xs text-muted-foreground">
                  <Users className="mr-1.5 inline size-3.5" /> 暂无显式授权成员
                </TableCell>
              </TableRow>
            ) : (
              rows.map((m) => (
                <TableRow key={m.user_id}>
                  <TableCell className="text-xs font-medium">{m.display_name || m.username}</TableCell>
                  <TableCell className="font-mono text-xs text-muted-foreground">{m.username}</TableCell>
                  <TableCell>
                    {canEdit ? (
                      <Select value={m.role} onValueChange={(v) => handleRoleChange(m.user_id, v as KbRole)}>
                        <SelectTrigger className="h-7 w-32 text-xs">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="viewer">只读 (viewer)</SelectItem>
                          <SelectItem value="admin">管理 (admin)</SelectItem>
                        </SelectContent>
                      </Select>
                    ) : (
                      <Badge variant={m.role === 'admin' ? 'default' : 'secondary'} className="text-[11px]">
                        {m.role === 'admin' ? '管理员' : '只读'}
                      </Badge>
                    )}
                  </TableCell>
                  {canEdit && (
                    <TableCell className="text-right">
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon-xs"
                        className="text-destructive hover:text-destructive"
                        onClick={() => handleRemove(m.user_id)}
                      >
                        <Trash2 className="size-3.5" />
                      </Button>
                    </TableCell>
                  )}
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </div>

      {canEdit && (
        <div className="flex justify-end">
          <Button type="button" size="sm" disabled={!dirty || saving} onClick={() => void handleSave()}>
            {saving ? <LoaderCircle className="size-3.5 animate-spin" /> : <Save className="size-3.5" />}
            保存成员列表
          </Button>
        </div>
      )}
    </div>
  )
}
