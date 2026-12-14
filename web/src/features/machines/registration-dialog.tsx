import { Copy } from 'lucide-react'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'

export function MachineRegistrationDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (v: boolean) => void }) {
  const origin = typeof window !== 'undefined' ? window.location.origin : 'http://<testx-ng-host>:18090'

  const winCmd = `# 1. 下载 pzagent-windows-x86_64.exe 至 C:\\pzagent\\pzagent.exe
# 2. 注册为登录后自启任务（保留 Win7/10/11 交互桌面会话）
$env:PZAGENT_PLATFORM_URL = "${origin}"
$env:PZAGENT_API_PORT = "19710"
C:\\pzagent\\pzagent.exe run`

  const linuxCmd = `# 1. 下载 pzagent-linux-x86_64 至 /usr/local/bin/pzagent 并 chmod +x
# 2. 启动或通过 systemd 服务接入平台（兼容 glibc 2.16+ / 麒麟 / 统信 / Ubuntu）
export PZAGENT_PLATFORM_URL="${origin}"
export PZAGENT_API_PORT=19710
/usr/local/bin/pzagent run`

  const copy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text)
      toast.success('已复制接入命令')
    } catch {
      toast.error('复制失败，请手动选中复制')
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>测试机接入引导（pzagent-ng）</DialogTitle>
        </DialogHeader>
        <Tabs defaultValue="windows" className="w-full">
          <TabsList className="grid w-full grid-cols-2">
            <TabsTrigger value="windows">Windows 7 / 10 / 11</TabsTrigger>
            <TabsTrigger value="linux">Linux / 麒麟 / UOS</TabsTrigger>
          </TabsList>
          <TabsContent value="windows" className="space-y-2 pt-2">
            <pre className="overflow-x-auto rounded-lg border bg-zinc-950 p-3 font-mono text-xs text-zinc-100">
              {winCmd}
            </pre>
            <div className="flex justify-end">
              <Button size="sm" variant="outline" onClick={() => void copy(winCmd)}>
                <Copy className="mr-1.5 size-3.5" /> 复制 Windows 命令
              </Button>
            </div>
          </TabsContent>
          <TabsContent value="linux" className="space-y-2 pt-2">
            <pre className="overflow-x-auto rounded-lg border bg-zinc-950 p-3 font-mono text-xs text-zinc-100">
              {linuxCmd}
            </pre>
            <div className="flex justify-end">
              <Button size="sm" variant="outline" onClick={() => void copy(linuxCmd)}>
                <Copy className="mr-1.5 size-3.5" /> 复制 Linux 命令
              </Button>
            </div>
          </TabsContent>
        </Tabs>
      </DialogContent>
    </Dialog>
  )
}
