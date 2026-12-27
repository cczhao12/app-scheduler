# 定时启停 · Rust 版

为飞牛 NAS 应用和 Docker 容器安排启停时间的轻量调度器。后端使用 Rust 重写为单个静态二进制，不再依赖 Python 运行时；界面针对手机端重新设计，同时保留桌面端的完整操作效率。

- 应用 ID：`fn-app-scheduler`（与上游保持一致，便于原地升级和数据迁移）
- 版本：`0.2.0`
- 平台：`x86`（x86_64，静态链接）

<p align="center">
  <img src="docs/screenshots/mobile-tasks.png" width="250" alt="手机端任务列表">
  <img src="docs/screenshots/mobile-preview.png" width="250" alt="手机端执行预览">
  <img src="docs/screenshots/mobile-editor.png" width="250" alt="手机端任务编辑">
</p>

## 功能

- **目标**：飞牛应用（`appcenter-cli` 启停）与 Docker 容器（`docker` CLI 启动、停止、拉取镜像）。
- **执行时间**：每天、工作日、自定义星期、每月指定日期、仅一次、固定间隔（1–10080 分钟）；每个任务最多 12 条规则、16 个子任务，同一分钟触发的步骤按列表顺序执行。
- **精细控制**：每个子任务可单独启用/停用；支持立即执行（可选择时段）、跳过下次、撤销跳过、暂停到指定时间、恢复计划。
- **执行预览**：未来 24 小时时间线，同一分钟对同一目标的启停冲突会高亮提示。
- **执行记录**：每步的开始/结束时间、耗时、输出与结果；正在执行的记录会自动刷新。
- **失败 Bark 通知**：支持自定义 Bark 服务器、设备 Key、分组、图标、通知级别与提示音，提供测试按钮；仅在任务失败时推送。Webhook 模块已删除。
- **开机恢复**：同一目标的「每天启动 + 每天停止」计划，可在 NAS 重启后按当前时段补做一次。
- **计划备份**：导出 JSON、导入备份（导入后默认停用），也可读取上游版本的备份文件。
- **手机端优化**：底部导航、底部操作面板、全屏任务编辑、44px+ 触控区域、安全区适配、跟随系统/浅色/深色主题、离线可用（无 CDN 资源）。
- **旧数据迁移**：自动兼容上游 `plan.sqlite3`，保留计划、执行记录、启停时间与跳过状态。

## 与原项目的关系（致谢与来源说明）

本项目是在功能层面借鉴以下开源项目后，使用 Rust **独立重写**的版本；调度规则、数据结构与交互思路参考了上游设计：

- 上游开源项目「定时启停」：<https://github.com/autool/fn-app-scheduler>（MIT License）
- 本仓库（Rust 重写版）：<https://github.com/cczhao12/app-scheduler>

具体说明：

1. 本项目**没有复制**上游的 Python 源代码、应用图标、界面组件或截图资源；Rust 后端、Web 界面、图标与构建脚本均为独立实现。
2. 上游项目的作者姓名、头像、个人主页、联系方式、打赏/反馈等个人信息模块，**均未出现在本仓库、应用界面、安装包或本文档中**。README 仅保留上方上游仓库 URL，用于说明来源与开源致谢。
3. 本版本相对上游的功能调整：
   - 删除设置页「爱快端口映射」模块，并移除相关后端代码、数据表和界面入口；
   - 删除 Webhook 通知，改为 Bark 通知；
   - 移除上游的「飞牛授权」OAuth 向导、qBittorrent 特殊退出流程、Docker 重建/更新动作以及玻璃外观自定义；
   - 重构为单个 Rust 静态二进制（内置界面资源），移除 Python 3.12 运行时依赖；
   - 自动清理旧版数据库中的 Webhook、爱快连接信息与旧 OAuth 凭据；
   - 新增面向手机端的响应式界面、底部面板操作与执行中自动轮询刷新。

更完整的差异与限制见下方「已知边界」。

## 安装与升级

要求：x86_64 飞牛 fnOS（建议 fnOS 1.1.3100 或更新版本），并使用飞牛管理员账号。

1. 获取构建产物 `fn-app-scheduler-0.2.0.fpk`（本地构建或 GitHub Actions 的 workflow artifact，本项目不发布 Release 或软件包）。
2. 打开飞牛 **应用中心 → 手动安装**，选择该 `.fpk` 文件。
3. 安装完成后从飞牛桌面打开 **定时启停**。

### 从上游版本升级

为避免破坏已有数据，本项目保留应用 ID `fn-app-scheduler`、包用户 `fnappscheduler` 与数据库文件名 `plan.sqlite3`。在已安装上游版本（如 `0.1.8`）的 NAS 上手动安装 `0.2.0` 即可原地升级：

- 首次启动时自动迁移数据库：计划、执行记录、下次执行时间、暂停/跳过状态、Bark（新配置）等会保留。
- 旧版 Webhook 配置表、爱快连接表、Docker 授权记录会被删除；旧版 `fnos-cli` 授权会话目录会在服务启动时清理。
- 仍包含爱快步骤的旧计划会显示「需要处理」并暂停执行，编辑保存或删除后即可恢复使用。
- 含旧版 Docker「重建容器 / 有更新时重建」动作的计划同样会被暂停，编辑并停用该步骤后保存即可。
- 同一应用 ID 不能与上游版本并存；如需回退，请先备份 `plan.sqlite3`。

卸载时应用中心会询问「保留数据」或「清空数据」；选择清空会删除计划、执行记录和 Bark 配置。

## 使用说明

- [使用指南](docs/USAGE.md)
- [安装与升级说明](docs/INSTALL_FNOS.md)
- [更新记录](CHANGELOG.md)

## 从源码构建

准备：

- Rust 稳定版工具链，并安装 `x86_64-unknown-linux-musl` 目标；
- `musl-gcc`（Debian/Ubuntu：`sudo apt-get install musl-tools`）；
- 飞牛官方 `fnpack 1.2.3`（Linux amd64，SHA-256：`54b97fa7b70968c4d05c79840f5daeff508957d0bb2062fdb0376d00d9615c93`）；
- Python 3（仅用于校验脚本）。

```bash
rustup target add x86_64-unknown-linux-musl

# 单元测试（11 项：校验、调度、预览、冲突、存储、迁移、Bark 配置等）
cargo test --locked --target x86_64-unknown-linux-musl

# 构建发布二进制 → 调用 fnpack → 校验 FPK → 生成 SHA-256 与审计 JSON
FNPACK_BIN=/path/to/fnpack bash scripts/build-fpk.sh

# 可选：可重复的 API / 调度 / Bark 冒烟测试
python3 scripts/smoke-test.py
```

构建产物位于 `dist/`：

| 文件 | 说明 |
| --- | --- |
| `fn-app-scheduler-0.2.0.fpk` | x86_64 飞牛安装包（唯一的平台产物） |
| `fn-app-scheduler-0.2.0.fpk.sha256` | 安装包 SHA-256 校验文件 |
| `fpk-audit.json` | 外层/内层归档、checksum、ELF 架构与静态链接审计结果 |

说明：

- 只构建 `x86` 平台；`scripts/build-fpk.sh` 不生成 ARM 包、容器镜像、Release 或任何软件包。
- `fnpack` 会把 `app/` 打成 `app.tgz`，并在 `manifest` 内写入 `app.tgz` 的 MD5 校验值；`scripts/verify-fpk.py` 会再次解包核对。
- 工作流 `.github/workflows/fpk.yml` 仅上传 workflow artifact，不会创建 Release 或推送标签。

## 本地开发

```bash
cargo run -- --listen 127.0.0.1:8787 --db /tmp/fn-app-scheduler-dev.sqlite3
```

然后打开 `http://127.0.0.1:8787/`。`--listen` 仅允许回环地址，免飞牛网关身份校验，**只用于本机开发与测试**；正式安装包由 `cmd/main` 以 `--socket $TRIM_APPDEST/app.sock` 启动，只接受飞牛网关（root 或网关 cgroup）连接并校验管理员请求头。

可选环境变量（开发/测试用）：

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `SCHEDULER_APPS_DIR` | `/var/apps` | 已安装应用清单的读取目录 |
| `SCHEDULER_APPCENTER_BIN` | `appcenter-cli` | 飞牛应用中心 CLI |
| `SCHEDULER_DOCKER_BIN` | `docker` | Docker CLI |

## 项目结构

| 路径 | 内容 |
| --- | --- |
| `src/model.rs` | 计划、步骤、触发器模型与 JSON 校验（兼容上游 `time_ids` 与旧格式） |
| `src/schedule.rs` | 本地时区调度、下次时间、暂停/跳过、预览冲突、开机恢复 |
| `src/store.rs` | SQLite 存储、数据迁移、Bark 配置、备份导入导出、执行队列 |
| `src/exec.rs` | `appcenter-cli` / `docker` 调用、输出清理、Bark 推送与失败文案脱敏 |
| `src/runner.rs` | 每分钟扫描、串行执行器、步骤状态与开机恢复线程 |
| `src/server.rs` | Axum 路由、网关管理员校验、CSRF/安全头、静态资源内嵌 |
| `src/main.rs` | Unix Socket / 本机回环 TCP 启动入口与网关对端校验 |
| `web/` | 无构建步骤的前端（原生 JS + CSS，由二进制内嵌） |
| `fn-app-scheduler/` | 飞牛 FPK 包骨架（manifest、生命周期脚本、配置、图标） |
| `scripts/` | `build-fpk.sh`、`verify-fpk.py`、`smoke-test.py` |
| `.github/workflows/` | CI 测试与 x86 FPK workflow artifact 构建 |

## 数据与安全

- 数据库：`$TRIM_PKGVAR/plan.sqlite3`（WAL 模式，权限 `0600`）。空闲扫描只在内存中读取计划，不执行外部命令。
- Bark 设备 Key 不会通过接口回显；更换 Bark 服务器时必须重新填写 Key，避免把已保存的 Key 发送到新地址。
- 网关模式要求 `X-Trim-Isadmin: true` 与唯一的 `X-Trim-Userid`；仅在 Unix Socket 上接受 root 或飞牛网关 cgroup 的连接。
- 所有写接口要求 `X-Scheduler-Request: 1`、JSON Content-Type，并拒绝 `Sec-Fetch-Site: cross-site/same-site`，同时启用 CSP、`nosniff`、`SAMEORIGIN` 等响应头。
- 失败通知文案会对 URL 凭据、查询参数以及 `password/secret/token/key` 形式的内容做脱敏。

## 已知边界

- **应用启停依赖飞牛系统命令**：通过 `appcenter-cli` 查询状态并启动/停止应用。若当前包账号未被飞牛授权访问应用中心，执行记录会给出明确错误；本版本不包含上游的 OAuth 授权向导。
- **Docker 依赖系统 `docker` CLI 权限**：通过 `docker ps/inspect/start/stop/pull` 操作容器。若包账号无法访问 Docker Socket，相关计划会失败并记录原因；本版本不包含飞牛 Docker OAuth 代理。
- **已移除的功能**：爱快端口映射、Webhook 通知、Docker 重建/更新动作、qBittorrent 专用优雅退出流程、玻璃外观自定义、关于/开发者信息页。
- **仅构建 x86_64**：未生成 ARM 或 `all` 平台包；未在本任务中发布任何 Release 或软件包。
- 应用与上游保持相同 app ID，不能与上游版本同时安装；升级前请按需备份数据。

## 许可证

本项目代码采用 [MIT License](LICENSE)。上游开源项目仅用于来源说明与设计借鉴，其版权归其贡献者所有（仓库链接见上）。第三方 Rust 依赖的许可证以 `Cargo.lock` 对应 crate 为准。
