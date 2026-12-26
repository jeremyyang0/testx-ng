# Design System Specification: TestX NG（Vercel × Claude 暖纸融合）

> 本规范基于 `VoltAgent/awesome-design-md` 的 `DESIGN.md` 标准编写，确立 **TestX NG** 自动化测试与超融合调度平台的统一视觉语言：**Vercel 极简工程骨架 × Claude 暖纸护眼底色**。所有前端页面、组件库更新与 AI 生成界面必须严格遵守本文件。

---

## 1. Visual Theme & Atmosphere（视觉基调与氛围）

- **定位**：高密度工程测试执行与运维控制台 + AI 智测与知识库工作台。
- **气质关键词**：克制（Restrained）、高信噪比（High Signal-to-Noise）、暖纸分层（Warm Paper Surfaces）、极细边界（Hairline Precision）、状态优先（Status-First）。
- **核心策略**：
  1. **工程控件走 Vercel 路线**：黑白高对比主交互、紧凑表格/表单密度、`1px` 极细边框、等宽数字对齐（`tabular-nums`），避免任何装饰性大阴影或霓虹渐变抢占信息密度。
  2. **表面层次走 Claude 暖纸路线**：亮色模式以极低饱和度暖纸色（`#fcfcfb` / `#f5f5f3` / `#ecece8`）替代刺眼纯白，暗色模式以暖炭灰（`#151514` / `#181816` / `#1c1c1a`）替代死黑，适合长时间阅读测试日志与知识库长文。
  3. **AI 专属点缀色克制隔离**：暖陶土橙（`#d97757` / Dark `#e28464`）**仅**用于 AI 智测助手、伴随宠物「小测」、RAG 引用高亮及极少数品牌锚点；全部工程状态（运行/通过/失败/告警）严格归属独立语义色。

---

## 2. Color Palette & Roles（色板与语义角色）

### 2.1 亮色模式（Light · 默认）

| 语义角色 | CSS 变量 | 色值 | 用途说明 |
| :--- | :--- | :--- | :--- |
| Primary Rail（最左主大类轨） | `--rail-bg` | `#ecece8` | 固定最左导航窄轨，形成沉稳锚点 |
| Secondary Sidebar（二级菜单栏） | `--sidebar` / `--secondary-bg` | `#f5f5f3` | 大类下的功能项列表背景 |
| Canvas（主工作区底板） | `--background` | `#fcfcfb` | 页面主画布，暖纸微明度护眼底色 |
| Elevated Surface（卡片 / 浮层） | `--card` / `--popover` | `#ffffff` | 表格容器、KPI 卡片、弹窗、下拉菜单 |
| Subtle Surface（表头 / 弱底块） | `--muted` / `--secondary` | `#f2f2f0` | 表头、次级按钮、代码块底色、搜索框内底 |
| Hover / Active Surface | `--accent` / `--sidebar-accent` | `#efefec` / `#ebebe8` | 列表悬浮态与二级菜单选中态 |
| Primary Ink（主文本） | `--foreground` | `#1c1b19` | 标题、正文、表格主内容 |
| Muted Ink（次级文本） | `--muted-foreground` | `#706d67` | 辅助元信息、时间戳、占位符、表头 |
| Primary Action（主 CTA） | `--primary` / `--primary-foreground` | `#1c1b19` / `#fcfcfb` | 主按钮（新建执行、保存、确认） |
| Hairline Border（常规边框） | `--border` | `rgba(28, 27, 25, 0.08)` | 卡片、表格、导航分割线 |
| Strong / Input Border（控件边） | `--input` | `rgba(28, 27, 25, 0.14)` | 输入框、下拉触发器、轮廓按钮 |
| AI Brand Accent（AI 专属点缀） | `--ai-accent` / `--ai-accent-soft` | `#d97757` / `rgba(217, 119, 87, 0.11)` | 小测光球、AI 徽标、RAG 引用高亮 |

### 2.2 暗色模式（Dark）

| 语义角色 | CSS 变量 | 色值 | 用途说明 |
| :--- | :--- | :--- | :--- |
| Primary Rail | `--rail-bg` | `#10100f` | 最深炭灰主轨 |
| Canvas | `--background` | `#151514` | 暖炭灰工作区底板（禁止纯 `#000`） |
| Secondary Sidebar | `--sidebar` / `--secondary-bg` | `#181816` | 二级导航栏 |
| Elevated Card | `--card` | `#1c1c1a` | 卡片与表格容器 |
| Popover / Dialog | `--popover` | `#21211e` | 浮层与下拉选择菜单 |
| Subtle / Hover Surface | `--muted` / `--accent` | `#232320` / `#282825` | 弱底块与悬浮态 |
| Primary Ink / Muted Ink | `--foreground` / `--muted-foreground` | `#f2f1ed` / `#8a8881` | 柔和米白正文与暖灰辅助文字 |
| Primary Action | `--primary` / `--primary-foreground` | `#f2f1ed` / `#151514` | 高对比反转主按钮 |
| Hairline / Input Border | `--border` / `--input` | `rgba(255, 252, 245, 0.09)` / `rgba(255, 252, 245, 0.15)` | 极细暖白描边 |
| AI Brand Accent | `--ai-accent` / `--ai-accent-soft` | `#e28464` / `rgba(226, 132, 100, 0.15)` | 暗色下保持温柔高辨识的陶土橙 |

### 2.3 工程语义状态色（严格独立，不与主色混用）

| 状态 | 亮色文本 | 暗色文本 | 徽标背景 / 细边框规则 |
| :--- | :--- | :--- | :--- |
| Success（通过 / 在线空闲 / 成功） | `#15803d` | `#4ade80` | `10%` 同色透明底 + `24%` 同色细边框 |
| Info（运行中 / 克隆中 / 模板机预执行） | `#1d4ed8` | `#60a5fa` | `10%` 同色透明底 + `24%` 同色细边框 |
| Warning（等待 / 维护 / 关机中 / 待处理） | `#b45309` | `#fbbf24` | `11%` 同色透明底 + `26%` 同色细边框 |
| Danger（失败 / 错误 / 超时 / 离线） | `#dc2626` | `#f87171` | `10%` 同色透明底 + `24%` 同色细边框 |
| Neutral（已取消 / 未知 / 默认） | `var(--muted-foreground)` | `var(--muted-foreground)` | `var(--muted)` + `var(--border)` |

---

## 3. Typography Rules（字体与排版层级）

- **主无衬线字体**：`'Google Sans Variable', 'PingFang SC', 'Hiragino Sans GB', 'Microsoft YaHei UI', 'Microsoft YaHei', 'Noto Sans CJK SC', 'Source Han Sans SC', system-ui, sans-serif`（纯本地 `@fontsource-variable/google-sans` SIL OFL 1.1 离线子集打包，严禁外链 CDN）。
- **等宽字体**：`'Google Sans Code Variable', 'SF Mono', ui-monospace, 'Cascadia Mono', Consolas, 'PingFang SC', 'Microsoft YaHei UI', monospace`（纯本地 `@fontsource-variable/google-sans-code` SIL OFL 1.1 离线子集打包），强制用于任务 ID、机器码、IP:Port、Cron、命令行脚本、日志流、Branch、Exit Code 及智测行内代码胶囊。
- **字重一致性**：亮色与暗色模式统一使用标准字重（`400 / 500 / 600 / 700`），避免拉丁可变字体与系统 CJK 字体因小数轴偏移产生粗细断层。
- **数字对齐**：所有 KPI 指标、百分比、耗时、表格数字、甘特图刻度强制启用 `font-variant-numeric: tabular-nums`。

| 层级 | 字号 | 字重 | 行高 | 字距 | 适用场景 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| Page Title (`h1`) | `20px` (`1.25rem`) | `600` | `1.3` | `-0.02em` | 页面主标题（无冗余顶栏面包屑） |
| Section / Card Title | `14px–15px` | `600` | `1.35` | `-0.015em` | 卡片头、分组标题、抽屉标题 |
| Body / Control | `13px–14px` | `400 / 500` | `1.5` | `0` | 正文、表单标签、按钮、表格内容 |
| Table Header / Meta | `11.5px–12px` | `500` | `1.4` | `0` | 表头、次级元信息、时间戳、徽标 |
| Micro Label | `10.5px–11px` | `500` | `1.3` | `0.02em` | 导航轨标签、状态角标、快捷键提示 |

---

## 4. Component Stylings（核心组件规范）

- **圆角阶梯**：小徽标/内嵌项 `6px`（`rounded-md`）、输入框/按钮 `8px`（`rounded-lg`）、卡片/表格容器/下拉菜单/弹窗 `10px–12px`（`rounded-xl`）、状态胶囊 `999px`（`rounded-full`）。
- **按钮（`Button`）**：
  - 默认高度 `32px`（`h-8`），紧凑操作 `28px`（`h-7`），仅一个主按钮（`variant="default"`）出现在同一动作组中；其余使用 `outline` / `ghost`。
  - 破坏性操作（删除机器、销毁克隆机）使用柔红底 `variant="destructive"`，并配二次确认。
- **下拉选择框（`Select`）**：
  - 全站统一使用基于 Radix `Popover` 的**限高带搜索下拉框**（[select.tsx](file:///f:/Code/PzAuto/NG/testx/web/src/components/ui/select.tsx)）：顶部固定搜索框、列表限高 `max-h-60`（`240px`）+ 薄滚动条、严格保持选项原序、弹窗内滚轮防冒泡、键盘方向键 + 即时回车选中。
- **数据表格（`.table-scroll`）**：
  - 独立白底卡片包裹（`bg-card` + `1px` 细边 + 微阴影）、表头 `height: 36px`（`bg-muted`）、数据行 `height: 44px`、悬浮淡化至 `bg-muted/50`。
- **信息提示与减噪**：
  - 严禁在标题、卡片、表单项下方堆砌大段灰色解释文字；复杂语义仅在标签右侧放紧凑 `?` 悬浮提示（`<HelpTip />`）。
- **状态徽标（`StatusBadge`）**：
  - 统一 `11.5px`、`font-medium`、浅语义底色 + 同色细描边，禁止高饱和度实心彩色标签扎眼。

---

## 5. Layout Principles（布局架构）

- **双栏无冗余顶栏导航壳层**：
  1. 最左主大类窄轨（`68px` / 移动端 `58px`，`--rail-bg`）：`TX` Logo + `执行 / 智测 / 知识 / 资产` + 底部 `配置`、告警与用户。
  2. 左侧二级功能面板（`212px`，`--secondary-bg`，支持平滑收起）：展示当前大类下的页面清单。
  3. 顶部多标签远程控制台栏（仅打开机器桌面/终端时按需浮现，平时零冗余顶栏）。
  4. 主工作区画布（`--background`）：默认内容最大宽 `1280px`（`max-w-7xl`），页面内边距 `18px–24px`，卡片间距 `14px–16px`。

---

## 6. Depth & Elevation（层级与阴影）

- **优先用明度与 `1px` 边框表达层级，克制使用阴影**：
  - Level 0（底层导航轨）：`--rail-bg`
  - Level 1（二级导航与画布）：`--secondary-bg` → `--background`
  - Level 2（内容卡片 / 表格）：`--card` + `1px solid var(--border)` + 亮色极轻投影 `0 1px 2px rgba(28, 27, 25, 0.03)`（暗色无投影）
  - Level 3（下拉菜单 / Tooltip / Popover / 抽屉）：`--popover` + `1px solid var(--border)` + `z-[60]` 柔和浮层阴影

---

## 7. Do's and Don'ts（红线与反模式）

- **Do（应当）**
  - 使用语义 CSS 变量（`bg-background` / `bg-card` / `text-muted-foreground` / `border-border`），确保亮暗模式自动同步。
  - 长列表、多选项表单统一使用全局带搜索 `<Select>`；数字、耗时、比率一律加 `tabular-nums`。
  - 表格列优先展示高价值状态与主标识，次要参数收进详情抽屉。
- **Don't（禁止）**
  - 禁止引入外部 CDN 字体、图标或样式脚本（保持 100% 离线可用）。
  - 禁止在主界面使用大面积彩色渐变背景、厚重投影或与红绿黄状态色冲突的鲜艳品牌按钮。
  - 禁止在页面或表单中新增冗余顶部面包屑条和大段常驻说明文案。
  - 禁止硬编码纯黑 `#000000` 或纯冷灰蓝破坏暖纸统一质感。

---

## 8. Responsive Behavior（响应式行为）

- **桌面宽屏（`≥ 1280px`）**：双栏导航常驻，KPI 4 列网格，详情/配置使用 `760px` 宽侧边抽屉（远程调试抽屉 `1200px`）。
- **中等视口（`768px–1279px`）**：允许一键折叠二级导航面板为 `0px`，筛选栏自动换行（`flex-wrap`），KPI 自适应 2 列。
- **窄屏（`< 768px`）**：主大类轨收缩至 `58px`，所有多列网格退化为单列，表格保持横向滚动不撑破布局。

---

## 9. Agent Prompt Guide（面向 AI Coding Agent 的快速提示）

在 `NG/testx/web` 中新增或改造页面时，请遵循：
1. 复用 `@/components/ui/*`（特别是已内置搜索与限高的 `@/components/ui/select`）、`@/shared/status-badge`、`@/shared/help-tip` 与 `@/shared/legacy-ui`。
2. 保持亮色暖纸（`#fcfcfb` 画布 / `#ffffff` 卡片 / `#1c1b19` 主按钮 / `rgba(28,27,25,0.08)` 细边框）与暗色暖炭（`#151514` 画布 / `#1c1c1a` 卡片）的统一层级；AI/小测专属元素可使用 `var(--ai-accent)`（`#d97757`）。
3. 严禁添加冗余顶部标题栏或冗长提示段，交付前务必同时检查亮/暗两种模式与 `npm run build` 0 报错。
