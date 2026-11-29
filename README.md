# 补色画室 · cloor

一个 Rust 驱动的个人配色工作台。粘贴、上传或拖入图片，查看原图的平均色和补色，复制 HEX 色值，下载与原图同尺寸的补色纯色 PNG。

计算全部在浏览器内完成：Rust 核心编译为 WebAssembly，在专用 Web Worker 中解码与分析，**图片不发送到任何服务器、不落盘**。站点是纯静态资源，可部署到 Cloudflare Workers 免费套餐（$0/月，静态资源请求免费不限量）。

## 运行

项目没有服务端代码：Rust 核心只编译为浏览器 WASM，站点是纯静态资源。需要支持 Rust 2024 edition 的工具链（建议当前 stable）来构建 WASM；CSS 由 Tailwind v4 CLI 在开发期编译（仅重建 CSS 时需要 Node）。两种产物均已入库，页面运行时零 Node 依赖、无打包工具、外部字体或网络资源。

WASM 与 CSS 产物已入库（`web/wasm/`，约 955 KB，gzip 后约 319 KB；`web/style.css`，约 25 KB），克隆后无需构建即可本地预览：

```sh
npx wrangler@4 dev
```

打开 <http://127.0.0.1:8787>（assets-only 本地预览无需登录 Cloudflare），在页面按 **Ctrl+V / Cmd+V** 粘贴剪贴板中的图片。复制图片本身或截屏即可；只复制文件路径、网页链接或文字不会提供图片数据。也可以上传或拖拽文件。也可以用任意静态服务器托管 `web/`（`.wasm` 需以 `application/wasm` MIME 提供；MIME 不符时 WASM 加载会退化为较慢的兼容路径）。

## 配色历史与对比

成功取色后自动保留最近 20 次记录；在「配色历史」勾选最多 4 组，可并排对比平均色与互补色。点击「恢复配色」后可继续复制 HEX 或下载原尺寸纯色 PNG，不会重复添加历史。清空工作台不会删除历史；可单独删除记录，或确认后清空全部历史。

每组历史色卡可「添加备注」或「编辑备注」，最多 500 字，支持多行。备注显示在历史列表及对比区；留空保存即可清除，取消或按 Esc 不会修改。备注属于整组平均色／互补色，不写入纯色 PNG，记录删除或超出 20 条上限时一并移除。

历史通过 `localStorage` 保存在当前浏览器、当前站点，刷新后仍可使用，不跨设备同步。只保存文件名、时间、尺寸、色值与备注，不保存原图，所以恢复记录不会显示原图。浏览器禁止存储时仅保留当前页面的记录，并提示无法持久保存；无痕窗口关闭或清除站点数据会移除历史。

## 颜色定义

- 将图片解码为 RGBA，在线性 sRGB 空间对**全部像素**求平均，而不是直接平均非线性 RGB 字节或只取主色。
- 按 Alpha 加权：透明部分不贡献颜色，半透明部分按不透明度贡献。没有铺底色；全透明图片提示错误。
- 将平均色转换为 OKLCH，色相旋转 180°，保持感知明度 `L` 和彩度 `C`。
- 如果补色超出 sRGB 色域，通过二分搜索降低彩度，保持明度与色相。页面明确标注此调整；不能保证所有颜色的补色都具有完全相同彩度。
- 黑、白、灰没有有效色相，补色仍为原来的中性色。结果最终量化为 8 位 sRGB，显示的 OKLCH 值是量化前的计算值，可能存在微小舍入差异。
- 这是 OKLCH 色相对置规则，不是 RGB 的 `255 - channel` 反相，也不是传统颜料色轮。

支持 PNG、JPEG、WebP、GIF，动画使用第一帧。保留 16 位 PNG 的通道和 Alpha 精度，直到最终颜色输出才量化为 8 位。单文件不超过 **20 MiB**，解码图像不超过 **1600 万像素**，在读取元数据之前设置 **128 MiB** 的解码分配预算。该预算是解码器的尽力限制，不是进程总内存的硬上限。浏览器内一次分析一张图片，粘贴新图会终止上一张的计算；16MP 大图在桌面 Chromium 实测约 2 秒（含 WASM 初始化），期间界面不阻塞。纯色 PNG 导出保留宽高，不保留原图透明度。

当前按解码后的像素作为 sRGB 处理；不做 ICC 色彩管理、EXIF 方向校正或广色域转换。因此广色域照片与专业图像软件的读数可能不同；需要严格配色时先导出为标准 sRGB 图片。

## 重建 WASM

`web/wasm/` 已入库，日常运行无需重建。修改 Rust 核心后：

```sh
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown --lib
wasm-bindgen --target web --out-dir web/wasm target/wasm32-unknown-unknown/release/cloor.wasm
```

`wasm-bindgen` CLI 版本必须与 `Cargo.toml` 中锁定的 `wasm-bindgen = "=0.2.121"` 一致（`cargo install wasm-bindgen-cli --version 0.2.121`）；升级时两者同步。产物请一并提交。

## 重建 CSS

`web/style.css` 是 Tailwind v4 的构建产物，源文件为 `web/tailwind.css`（工具类从 `web/index.html` 与 `web/app.js` 扫描）。产物已入库，日常运行无需重建。修改页面结构或样式后：

```sh
npm ci
npm run build:css
```

`@tailwindcss/cli` 在 `package.json` 中锁定为 `4.3.5`，仅为 devDependency，不参与页面运行时。`app.js` 动态生成节点的语义类（`.history-row`、`.comparison-card` 等）定义在 `web/tailwind.css` 的 `@layer components` 中，浏览器测试依赖这些类名，请勿改动。产物请一并提交。

## 部署到 Cloudflare Workers

纯静态托管（assets-only，无 Worker 脚本），免费套餐即可，无 CPU 计费、无 KV/R2/D1：

```sh
npx wrangler@4 login
npx wrangler@4 deploy
```

配置见 `wrangler.jsonc`；部署前确认 `web/wasm/` 是最新构建。回滚用 `npx wrangler@4 rollback`。

线上地址：<https://cloor.sereniblue.com>（自定义域名）· <https://cloor.actrue.workers.dev>。

### 自定义域名

`wrangler.jsonc` 用 `routes` + `custom_domain: true` 声明 `cloor.sereniblue.com`；部署时 Cloudflare 自动创建并托管 DNS 记录与证书，无需手动配 DNS。前提：

- `sereniblue.com` 是与 Worker 同一 Cloudflare 账户下的活跃 zone；
- 部署令牌需要 Zone → Workers Routes → Edit 权限（“Edit Cloudflare Workers” 模板默认包含；令牌的 zone 范围需覆盖 sereniblue.com）。

### 推送即自动构建部署

`.github/workflows/deploy.yml`：推送到 `master` 后 GitHub Actions 自动执行 fmt/clippy、原生核心测试、从 Rust 源码重建 WASM、WASM 对拍测试、从 `web/tailwind.css` 重建 CSS，然后 `wrangler deploy`。需要在仓库 Secrets 中配置：

- `CLOUDFLARE_API_TOKEN`：Cloudflare API 令牌（权限 Account → Workers Scripts → Edit 与 Zone → Workers Routes → Edit，可用 “Edit Cloudflare Workers” 模板创建）；
- `CLOUDFLARE_ACCOUNT_ID`：Cloudflare 账户 ID。

设置方式（令牌在终端隐藏输入，不进聊天记录）：`gh secret set CLOUDFLARE_API_TOKEN -R FactrueSolin/cloor`。`web/.assetsignore` 排除不应发布的文件（如 `.hallmark/`）。

## 验证

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
node --check web/app.js
```

修改 `web/tailwind.css` 或 `web/index.html` 后需 `npm run build:css` 重建并提交 `web/style.css`。

Rust 测试在本机原生运行，覆盖线性平均、Alpha 权重、中性色、色相旋转、色域映射、16 位 PNG 精度、解码预算、动画首帧、上传错误和 PNG 导出像素／尺寸——与浏览器 WASM 是同一份核心代码。

WASM 对拍测试（需要 wasm32 target、匹配的 `wasm-bindgen-test-runner` 和 Node；在 Node 中无头运行，无需浏览器驱动）：

```sh
cargo test --release --target wasm32-unknown-unknown --lib
```

可选浏览器检查（需要 Python、`Pillow`、`playwright` 和 Playwright Chromium；不再构建 Rust 后端，直接静态托管 `web/`）：

```sh
python tests/browser_smoke.py
```

如果端口 3000 已有托管 `web/` 的静态服务（例如 `npx wrangler@4 dev --port 3000`）运行，可用 `python tests/browser_smoke.py --existing-backend`：测试直接使用现有服务，不启动或关闭它。

测试检查上传、图片粘贴事件、拖拽事件、错误恢复、多个屏幕宽度、真实下载 PNG 的每个像素和尺寸，以及 16 位 PNG 低 Alpha 精度在浏览器 WASM 路径下的结果。还会检查历史刷新保留、四组对比、恢复导出、20 条上限、删除与清空确认、跨标签页同步、键盘焦点和存储异常回退；备注覆盖多行保存、纯文本安全显示、刷新保留、取消／Esc、清空及编辑期间记录被删除。默认模式要求端口 3000 空闲，测试完成后关闭临时服务。截图和下载文件存放在被 Git 忽略的 `target/browser-smoke/`。粘贴／拖拽使用模拟的浏览器事件，复制测试只验证写入函数调用，不读写系统剪贴板；实际截图粘贴与系统复制需要手动确认。
