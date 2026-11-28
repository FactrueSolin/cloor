# cloor · Cloudflare Workers 重构计划

状态：已上线（Phase 0–4 全部完成；GitHub 推送自动构建部署已验证）。见 §10 实施记录。

## 0. 决策记录（重构前，已由 FactrueSolin 在讨论中确认）

### D1 · 架构方向：方案 B

计算全部在浏览器完成（Rust → WASM），Cloudflare Worker 仅做 Static Assets 静态托管；不保留服务端 `/api/*`。图片不出浏览器，隐私表述升级。

### D2 · 实现方式：Rust WASM 化，不做 TypeScript 重写

理由：保持功能一致性。canvas 解码只有 8 位且预乘 Alpha 往返有舍入，会破坏 16 位 PNG 精度与 Alpha 保真承诺；现有 20+ 条核心测试是颜色语义的最终防线，同一份 Rust 代码编译到 WASM 可原样保留。接受代价：新增 wasm-pack 构建步骤、首次加载约 1 MB（gzip，待 spike 实测）的 WASM 资源。

### D3 · 价格决策：Workers Free 套餐，$0/月

| 项目 | 决策 | 依据 |
| --- | --- | --- |
| 套餐 | **Workers Free，不开通 Paid** | B 路径无服务端计算，不触发 CPU 计费；免费套餐 10 ms CPU 限制只约束 Worker 脚本，与纯静态托管无关 |
| 静态资源请求 | 免费、不限量 | 官方定价明确：requests to static assets are free and unlimited |
| 存储/数据库 | 不引入 KV/R2/D1/Queues，$0 | 历史在 `localStorage`，无服务端持久化需求 |
| 域名 | 先用免费 `*.workers.dev` 子域名 | 自定义域名需自购域名，不在本次决策内，后续可选 |
| 构建/部署工具 | wasm-pack（cargo 安装）、wrangler（npx），均免费 | 页面运行时仍零 Node 依赖 |

免费套餐仍需留意的边界（均不构成当前障碍）：

- 若后续给 Worker 加脚本（如自定义响应头），脚本调用计入免费额度 **10 万次请求/天**；静态资源本身仍免费不限量。纯 assets-only 部署无此消耗。
- 静态资源单文件 ≤25 MiB、每版本 ≤20,000 个文件：WASM 预计 1–3 MB，远低于上限。
- 免费套餐请求体 100 MB 上限与 B 路径无关（图片不再上传）。

**重新评估价格的触发条件**：

1. 未来需要服务端 API（转方案 A）→ 必须 Workers Paid：**$5/月起**，含每月 1000 万请求 + 3000 万 CPU ms，超出部分 $0.30/百万请求、$0.02/百万 CPU ms；且需接受 §6 的尺寸/内存上限下调。
2. 免费额度或静态资源限制不够用（个人工具场景预计不会发生）。

除上述触发条件外，本次重构及部署的经常性成本为 **$0**。

### D4 · 评审决策：不保留原生服务（2026-07-14，评审线程意见，FactrueSolin 确认执行）

「此版本无需保留原生，是全面 cloudflare worker 化」。删除 axum/tokio 传输层、本机二进制与 `/api/*` 参考实现；项目只剩 Rust 核心（编译为浏览器 WASM）+ 纯静态 Workers 部署。§5 Phase 2 第 5 步（本机 axum 简化为静态服务）与 §7 「本机服务模式回退」被本决策取代。核心规则测试仍在本机原生 `cargo test` 运行（同一份代码，不构成产品意义上的原生支持）；本地预览改用 `npx wrangler@4 dev` 或任意静态服务器。

## 1. 现状盘点

| 组成 | 位置 | 说明 |
| --- | --- | --- |
| 颜色核心 | `src/color.rs` | 线性 sRGB、Alpha 加权全像素平均；OKLCH 色相 +180°；超色域时二分降彩度；保留 8/16 位与 f32 精度直到最终量化 |
| HTTP 服务 | `src/main.rs` | axum 0.8 + tokio；`POST /api/analyze`（原始图片字节，≤20 MiB）、`POST /api/render`（JSON → 纯色 PNG 下载）；`/`、`/style.css`、`/app.js` 用 `include_str!` 内嵌；Semaphore(2) + `spawn_blocking` |
| 解码防线 | `src/main.rs` | `image` 0.25（png/jpeg/webp/gif，纯 Rust 解码器）；先查尺寸（≤1600 万像素）再预留输出缓冲，128 MiB 分配预算在解析元数据前生效 |
| 前端 | `web/`（无构建、无 Node） | `app.js` 仅两处 `fetch`（analyze/render）；历史、备注、对比全在 `localStorage`，与后端无关 |
| 测试 | `src/*.rs` 内嵌测试、`tests/browser_smoke.py` | Rust 测试覆盖颜色规则与 HTTP 行为；Playwright 冒烟覆盖上传/粘贴/拖拽/历史/下载像素 |

隐私现状（README 明示）：图片只发到**本机** Rust 服务，不落盘、不上传第三方。

## 2. 平台约束（已对照 Cloudflare 官方文档核实）

| 约束 | Workers Free | Workers Paid |
| --- | --- | --- |
| 每 isolate 内存 | 128 MB | 128 MB |
| CPU 时间/请求 | **10 ms** | 默认 30 s，`limits.cpu_ms` 最高 5 min |
| 请求体上限（Free/Pro 域名） | 100 MB | 100 MB（Pro）/200 MB（Business） |
| 静态资源请求 | 免费、不限量 | 免费、不限量 |
| Worker 代码体积 | 64 MiB（未压缩） | 64 MiB |

推论：

1. **免费套餐跑不了服务端图片解码**：10 ms CPU 连一张小图的解码都勉强，20 MiB/16MP 图完全不可能。服务端方案必须付费（$5/月起）。
2. **128 MB 内存装不下现有预算**：20 MiB 输入 + 128 MiB 解码预算 + WASM 运行时开销必然超限；16MP RGBA16 的像素缓冲单独就是 128 MB。服务端方案必须下调 `MAX_PIXELS`/`max_alloc` 并实测。
3. **Semaphore(2) 语义不可移植**：Workers 的全局状态只存在于单个 isolate 内，跨请求/跨 isolate 不共享，进程级并发闸门没有意义，需删除（429 行为随之消失）。
4. `tokio::task::spawn_blocking`、多线程 runtime、TCP 监听在 `wasm32-unknown-unknown` 上均不可用，传输层必须重写。
5. 20 MiB 上传 < 100 MB 请求体上限，这一条不构成障碍。

## 3. 方向决策：计算放在哪里

### 方案 A：Rust → WASM，在 Worker 里做服务端处理

用 `workers-rs`（`http` feature 提供 axum 集成）把现有 Router 搬进 Worker，`image` crate 直接编译到 `wasm32-unknown-unknown`。

- 优点：前端几乎不动，`/api/*` 契约保留，"重构" 最贴近字面。
- 代价：必须付费套餐；必须下调像素/内存上限（产品能力缩水）；图片要上传到 Cloudflare 边缘节点，**README 的隐私承诺需要改写**；并发限制删除；WASM 解码比原生慢，大图解码 CPU 需实测。

### 方案 B（推荐）：Rust → WASM 在浏览器里算，Worker 只做静态托管

把 `color.rs` + 解码/导出逻辑用 `wasm-bindgen` 编译成浏览器 WASM，`app.js` 直接调用；Worker 用 Static Assets 托管 `web/`，不需要任何服务端计算。

- 优点：
  - 颜色规则、16 位精度、全部现有核心测试**原样保留**（同一份 Rust 代码）；
  - 免费套餐即可，静态资源请求不限量，无 CPU/内存墙（用户设备承担计算）；
  - 隐私升级为「图片不出浏览器」，比现状更强，README 叙事一致；
  - 无服务端状态、无 KV/R2/D1，运维面最小。
- 代价：
  - 前端两处 `fetch` 改为 WASM 调用，取消/竞态逻辑要跟着改（见 §5）；
  - 首次加载多一个 WASM 资源（`image` 四格式解码器预计 1–3 MB，gzip 后约 1 MB，需实测）；
  - 构建链新增 `wasm-pack`/`wasm-bindgen-cli`（cargo 安装即可，页面运行时仍无 Node；部署工具 wrangler 需要 Node）；
  - 低端设备解码 16MP 大图耗时转移到客户端，需放进 Web Worker 避免卡 UI。

### 方案 C：TypeScript 重写 + OffscreenCanvas（不推荐）

Workers 里用 `createImageBitmap`/`OffscreenCanvas` 取像素再做线性平均。会丢失 16 位 PNG 精度（canvas 只有 8 位），现有 `sixteen_bit_png_preserves_low_alpha_weights` 等测试直接失效，等于放弃项目核心卖点。仅当未来决定放弃精度承诺时才考虑。

### 建议（已采纳）

**选 B**。这是一个个人配色工作台：计算量小、无共享状态、隐私是明确卖点，B 用免费套餐保住全部颜色语义，A 则花钱买能力缩水加隐私降级。

**决策点（已确认）**：开发者接受「图片不再发送到任何服务器、计算全部在浏览器完成」，并确认 Rust WASM 化而非 TS 重写，见 §0 决策记录 D1–D3。

## 4. 共同前置：核心与传输层分离（Phase 1）

无论 A/B，先做这一步，且**不改变任何现有行为**（`cargo run` 照常工作）：

1. 拆成 workspace：`crates/cloor-core`（lib）+ 现有 axum 二进制（或同 crate `lib.rs` + `main.rs`，规模小，后者也够用）。
2. core 暴露：
   - `analyze_bytes(&[u8]) -> Result<Analysis, CoreError>`（现 `main.rs` 的格式识别、`bounded_decoder`、尺寸检查整体迁入）；
   - `render_png(width, height, [u8;3]) -> Result<Vec<u8>, CoreError>`；
   - 常量 `MAX_UPLOAD`、`MAX_PIXELS`、解码预算。
3. 错误类型去 HTTP 化：`ApiError(StatusCode, String)` 换成 core 错误枚举（`Invalid / TooLarge / Unsupported / Decode / Transparent / Internal`，携带现有中文文案），由传输层映射状态码。A/B 两端复用同一套文案。
4. 测试迁移：颜色规则、解码预算、首帧、16 位精度等纯逻辑测试进 core；HTTP 状态码/信号量测试留在二进制层。
5. 验收：`cargo test`、`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check` 全绿，`node --check web/app.js` 不变。

## 5. 方案 B 实施步骤（推荐路径）

### Phase 0：spike（半天–1 天）

- `rustup target add wasm32-unknown-unknown`，验证 `image`（default-features=false，png/jpeg/webp/gif）+ core 能编译；记录 WASM 体积（原始/gzip）。
- 用 16MP 样图在浏览器实测解码+分析耗时与峰值内存，确认 Web Worker 方案可行。

### Phase 2：浏览器 WASM（2–4 天）

1. 新增 `wasm-bindgen` 导出层（薄封装，不写业务逻辑）：
   - `analyze(bytes: &[u8]) -> Result<JsValue, JsValue>`（`serde-wasm-bindgen` 序列化 `Analysis`，错误为现有中文文案字符串）；
   - `render_png(width, height, r, g, b) -> Result<Vec<u8>, JsValue>`。
2. 构建：`wasm-pack build --target web --out-dir web/wasm`（或 cargo + wasm-bindgen-cli）。产物是否入库二选一：入库（克隆即跑，符合项目「无构建工具」气质）或 CI 构建 + `.gitignore`。建议入库并在 README 写明重建命令。
3. `app.js` 改造（保持现有 UI/文案/历史逻辑不动）：
   - WASM 放进**专用 Web Worker**：16MP 解码会阻塞主线程数百毫秒以上；现有 `AbortSignal` 取消改为 `worker.terminate()` + 重建，`requestGeneration`/`downloadGeneration` 竞态守卫保留。
   - `fetch("/api/analyze")` → postMessage 图片字节（transferable）→ 收 `Analysis` JSON；错误路径沿用 `responseError` 的展示逻辑。
   - `fetch("/api/render")` → WASM `render_png` → `Blob([bytes], {type:"image/png"})` → object URL 下载，文件名仍 `complement.png`。不用 canvas，避开 Safari 画布尺寸限制，且与现有 Rust 导出逐像素一致。
   - WASM 加载失败/被禁用时给出明确降级提示（可选：保留「本机 `cargo run` 服务模式」作为回退，见 §7）。
4. Worker 侧：`wrangler.jsonc` 配 `assets = { directory = "./web" }`，纯静态、无脚本（或仅加安全/缓存头的极简脚本）；`web/_headers` 给 WASM 配长缓存（文件名带内容 hash 时）。
5. 本机 axum 服务简化为静态文件服务（`/api/*` 移除或仅留作测试），`cargo run` 仍是本地预览入口。

### Phase 3：测试与验证（1–2 天）

- core 测试原样通过（颜色语义的最终防线）。
- 新增 `wasm-bindgen-test`：analyze/render 与原生结果对拍（含 16 位低 Alpha 用例 `#[156,0,213]`、全透明报错、色域调整标记）。
- `tests/browser_smoke.py` 改造：不再构建/启动 Rust 后端，改为静态服务 `web/`（或 `wrangler dev`）；上传/粘贴/拖拽/历史/对比/下载像素与尺寸检查全部保留。`--existing-backend` 模式语义更新。
- 手动验证：真实剪贴板粘贴、手机上传、20 MiB 边界图、16MP 大图耗时、WASM 加载失败提示。
- `node --check web/app.js`、`cargo clippy/fmt` 照旧。

### Phase 4：部署与文档（半天）

- `npx wrangler deploy`（免费套餐）；自定义域名可选。
- README 改写：运行/构建/部署方式、隐私表述升级为「图片不出浏览器」、WASM 体积与加载说明、验证命令更新。

## 6. 方案 A 实施步骤（备选路径，仅当决定保留服务端 API）

1. Phase 0 spike：验证 `workers-rs`（`http` + axum feature）承载现有 Router；`image` 编译到 wasm；在 `wrangler dev` 与付费预览环境实测 16MP/20 MiB 样图的 CPU 与内存。
2. 传输层重写：`#[event(fetch)]` 入口接 axum Router；删除 tokio 多线程/`spawn_blocking`/Semaphore（解码同步执行，CPU 计入请求）；`DefaultBodyLimit` 保留 20 MiB。
3. **限制下调（产品决策，需确认）**：为塞进 128 MB isolate，建议 `max_alloc` 降到 48–64 MiB、`MAX_PIXELS` 降到约 800 万，或对 16 位图单独设更低像素上限；以 spike 实测为准。README 的 20 MiB/1600 万像素/128 MiB 预算表述同步修改。
4. `wrangler.toml`：`[build] command = "worker-build"`，`[limits] cpu_ms` 按需（默认 30 s 预计够用）；付费套餐开通。
5. 测试：core 测试不变；HTTP 测试改为对 worker 入口的集成测试（`wrangler dev` + 现有 Playwright 冒烟指向 8787 端口）；补 413/400 行为与超大图拒绝的实测。
6. 文档：隐私表述改为「图片发送到 Cloudflare 边缘节点处理，不落盘」；明确付费依赖与新的尺寸上限。

## 7. 风险与回退

| 风险 | 影响 | 缓解 |
| --- | --- | --- |
| `image` 某解码器在 wasm 目标编译/行为异常 | 阻塞 | Phase 0 spike 先验证四格式；纯 Rust 解码器社区已有浏览器先例，置信度高 |
| WASM 体积/首次加载（B） | 体验 | 实测 gzip 体积；长缓存；加载态提示 |
| 低端设备解码大图慢（B） | 体验 | Web Worker + 进度/忙碌态；必要时提示缩小图片 |
| 128 MB OOM / CPU 超限（A） | 功能 | 下调限制并实测；付费套餐；`cpu_ms` 调整 |
| 隐私叙事变化（A） | 产品 | 决策点先确认，README 同步 |
| 取消/竞态语义变化（B） | 正确性 | terminate+重建 Worker，保留 generation 守卫，冒烟覆盖 |

回退策略：Phase 1 之后 axum 二进制始终可用；B 路径可保留「本机服务模式」作为 WASM 不可用时的回退（前端双通道，成本约半天，可选）；Workers 部署自带版本回滚（`wrangler rollback`）。在 parity 验证通过前不删除任何现有测试。

## 8. 工作量汇总（推荐路径 B）

| 阶段 | 内容 | 估时 |
| --- | --- | --- |
| Phase 0 | wasm 编译/性能 spike | 0.5–1 天 |
| Phase 1 | core 分离（A/B 共用） | 1 天 |
| Phase 2 | WASM 导出 + 前端改造 + 静态 Worker | 2–4 天 |
| Phase 3 | 测试迁移与验证 | 1–2 天 |
| Phase 4 | 部署 + README | 0.5 天 |

合计约 5–8 个工作日。A 路径约 4–6 天，但含付费开通与限制下调的产品确认。

## 9. 明确不做的事

- 不引入 KV/R2/D1/队列：历史在 `localStorage`，无服务端持久化需求。
- 不改颜色算法、不改历史/备注/对比功能。
- 不做 ICC/EXIF/广色域支持（现状即不支持，保持 README 声明）。
- 不引入前端框架或打包器；页面运行时仍零 Node 依赖。

## 10. 实施记录（2026-07-14）

### 落地结构与计划的差异（均为等价或更优选择）

- **单 crate + feature 门**而非 workspace：`server`（默认，axum/tokio）与 `wasm`（wasm-bindgen/serde-wasm-bindgen）两个 feature；wasm 构建 `--no-default-features --features wasm` 不拉任何 HTTP 依赖。规模小，避免 workspace 开销。
- **CoreError 三variant**（`Invalid(String) / TooLarge / Internal(String)`）而非 §4 草拟的六variant：现有文案全部保留，状态码映射只区分 400/413/500 三类，一一对应；细分 variant 不携带额外信息。
- **构建用 cargo + wasm-bindgen CLI**（本机已有 0.2.121）而非 wasm-pack；`Cargo.toml` 锁定 `wasm-bindgen = "=0.2.121"`，升级需与 CLI 同步。
- **bin 改名 `cloor-server`**：同名 cdylib + bin 在 MSVC 上 PDB 文件名冲突（cargo 警告未来会成硬错误）。`cargo run` 不受影响。
- **本机 `/api/*` 保留为原生参考实现**（§5 允许的「仅留作测试」）：HTTP 测试与对拍基准不删；部署产物不含任何 API。
- **取消语义**：`cancelWork()` 终止 Web Worker 并清空 pending 请求，下次请求懒重建；`generation` 竞态守卫原样保留。

### Phase 0 实测（桌面 Chromium，本机）

| 指标 | 实测 | 计划估计 |
| --- | --- | --- |
| WASM 体积（wasm-bindgen 处理后） | 955 KB | 1–3 MB |
| gzip 后 | **319 KB** | 约 1 MB |
| 16MP（4000×4000）上传→出结果 | 约 1.9 s（含 Worker 启动 + WASM 初始化，两次测量 1.97/1.91 s） | 数百 ms–秒级 |
| 16MP 纯色 PNG 导出+下载 | 0.23 s | — |

`image` 四格式解码器在 `wasm32-unknown-unknown` 编译、运行均正常；Web Worker 方案成立，UI 不阻塞。

### 验证结果

- 原生：`cargo test` 22 通过（含新增 core 上传上限/全透明文案测试）；`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check`、`node --check web/app.js` 全绿。
- WASM 对拍：`cargo test --release --target wasm32-unknown-unknown --no-default-features --features wasm --lib` 8 通过（Node 无头，`WASM_BINDGEN_USE_NODE_EXPERIMENTAL=1` 已写入 `.cargo/config.toml`）；含 16 位低 Alpha `[156,0,213]`、全透明报错、色域标记、render 逐字节一致。
- 浏览器冒烟：`python tests/browser_smoke.py` 全部 PASS，且对静态服务器与 `cargo run`（`--existing-backend`）各跑一遍；新增手工构造 16 位 RGBA PNG 的浏览器端到端精度用例（期望 `#9C00D5`）。冒烟不再构建 Rust 后端。
- 部署配置：`npx wrangler@4 deploy --dry-run` 通过，产物为 assets-only 的 no-op worker + `web/` 静态资源。

### 待办

- 手动验证项（计划 §Phase 3）：真实系统剪贴板粘贴、手机上传、WASM 加载失败提示，需人工确认。
- 可选后续：WASM 文件名内容 hash + 长缓存（当前文件名固定，依赖默认 ETag 协商缓存）。

### 评审后调整（D4：移除原生支持）

- 删除 `src/server.rs`、`src/main.rs`、`[[bin]]`、`server`/`wasm` feature 门及 axum/tokio/tower/serde_json 依赖；wasm-bindgen 导出层无条件编译，构建命令简化为 `cargo build --release --target wasm32-unknown-unknown --lib`。
- 5 条 HTTP 测试随传输层删除；核心规则测试不受影响：原生 **17 通过** + WASM 对拍 **8 通过**，clippy/fmt/`node --check` 全绿；浏览器冒烟（静态服务器模式）全部 PASS。

### Phase 4 完成：上线与自动构建（2026-11-28）

- **线上地址**：<https://cloor.actrue.workers.dev>（免费套餐 assets-only，符合 D3）。首次部署用本机 wrangler OAuth 完成；实测首页/WASM 200（`application/wasm`）。
- **发布卫生**：新增 `web/.assetsignore` 排除 `.hallmark/` 设计工具产物（首次部署曾误发布，已排除并重部，线上 404 确认）。
- **自动构建**：`.github/workflows/deploy.yml`——推送 `master` 触发 fmt/clippy → 原生核心测试 → 从源码重建 WASM → WASM 对拍 → `wrangler deploy`。仓库 Secrets：`CLOUDFLARE_API_TOKEN`（用户创建，Workers Scripts Edit 权限）+ `CLOUDFLARE_ACCOUNT_ID`。
- **端到端验证**：GitHub Actions 实跑全绿（2m14s，17 原生 + 8 对拍），CI 部署新版本后线上复核 200。CI 用最新 stable Rust 重建，WASM 体积与本机略有差异（998 KB vs 977 KB），对拍测试保证行为一致。
- 小尾巴（不阻塞）：GitHub 提示 `actions/checkout@v4`、`wrangler-action@v3` 的 Node 20 已弃用（被强制跑在 Node 24），后续可升版本。
- 本地预览入口改为 `npx wrangler@4 dev`（assets-only，无需登录）；README 同步改写。
- 对拍基准不再依赖本机 API：WASM 测试的期望值是硬编码的原生结果（如 `[156,0,213]`），且核心规则测试与 WASM 跑的是同一份代码。
