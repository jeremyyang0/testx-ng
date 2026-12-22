import { fileURLToPath, URL } from 'node:url'
import { defineConfig, loadEnv } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'

// 沿用原 TestX Vite 7 + Tailwind v4 配置，支持实时日志与远程调试长连接代理。
export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, process.cwd(), '')
  const target = env.VITE_PROXY_TARGET || 'http://127.0.0.1:18090'
  return {
    plugins: [react(), tailwindcss()],
    resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } },
    base: env.VITE_PUBLIC_PATH || '/',
    server: {
      port: Number(env.VITE_PORT || 3100),
      proxy:
        env.VITE_USE_PROXY === 'false'
          ? undefined
          : {
              '/api': { target, changeOrigin: true, ws: true, timeout: 0, proxyTimeout: 0 },
              '/reports': { target, changeOrigin: true },
              '/healthz': { target, changeOrigin: true },
              '/docs': { target, changeOrigin: true },
              '/openapi.yaml': { target, changeOrigin: true },
            },
    },
    build: {
      outDir: 'dist',
      chunkSizeWarningLimit: 600,
      rollupOptions: {
        output: {
          manualChunks(id) {
            if (!id.includes('node_modules')) return undefined
            if (id.includes('@novnc/novnc')) return 'vendor-vnc'
            if (id.includes('recharts') || id.includes('d3-')) return 'vendor-charts'
            if (id.includes('@tanstack/react-query')) return 'vendor-query'
            if (
              id.includes('react-router') ||
              id.includes('node_modules/react-dom') ||
              id.includes('node_modules/react/')
            ) {
              return 'vendor-react'
            }
            if (id.includes('radix-ui') || id.includes('@radix-ui') || id.includes('lucide-react') || id.includes('sonner')) {
              return 'vendor-ui'
            }
            return undefined
          },
        },
      },
    },
  }
})
