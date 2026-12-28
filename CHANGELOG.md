# 更新记录

## 0.3.0

恢复飞牛授权并优化任务列表交互与刷新体验。

- 新增「设置 → 飞牛授权」：填写本机飞牛 HTTPS 地址，通过官方 `fnos-cli`（随 FPK 分发的 0.7.0，x86_64）完成设备授权码流程；授权令牌只保存在 `$TRIM_PKGVAR/fnos-cli`（0700），由 CLI 自动续期。
- 新增 `/api/fnos`、`/api/fnos/begin`、`/api/fnos/confirm`、`/api/fnos/check`、`/api/fnos/disconnect` 接口：只接受本机 HTTPS 地址，授权链接校验主机与端口，失败时只返回固定文案。
- 已授权「应用中心」时，飞牛应用的启停与状态读取通过授权接口执行；已授权「Docker」时，容器列表/状态/启停/拉取镜像通过授权接口执行（含状态读回确认与重复操作识别）。未授权对应作用域时继续使用本机 `appcenter-cli` / `docker` CLI，权限不足的错误会指向飞牛授权。
- 任务卡片默认折叠为一行（标题、标签、下次执行、启用开关），右侧新增展开/收起按钮；展开状态在自动刷新时保持。
- 修复任务列表滚动时偶发页面位置闪动：自动刷新改为按区域/任务卡片就地更新 DOM，仅切换页面时播放入场动画，不再整页重建。
- 构建：新增 `scripts/prepare-fnos-cli.py` 下载并校验 `fnos-cli` 与许可文件；`build-fpk.sh`、`fpk.yml`、`verify-fpk.py` 同步更新（仅允许调度器与固定哈希的 `fnos-cli` 两个 ELF）。
- `cmd/main` 启动时准备并保留 `$TRIM_PKGVAR/fnos-cli` 会话目录（不再删除）；卸载选择清空数据时一并删除。

## 0.2.0

首个 Rust 重写版本。

- 使用单个静态链接的 Rust 二进制替代 Python 服务，移除 Python 运行时依赖。
- 保留核心调度能力：每天、工作日、自定义星期、每月、仅一次、固定间隔；多规则、多步骤与按时间点绑定；暂停、跳过、立即执行、开机恢复。
- 执行预览支持未来 24 小时时间线与同目标启停冲突提示。
- 保留 `fn-app-scheduler` 应用 ID 与 SQLite 表结构，可原地升级并迁移上游计划、执行记录与状态。
- 新增/调整：删除爱快端口映射模块与设置页入口；删除 Webhook，改为 Bark 失败通知（含测试按钮）；移除上游作者信息、头像、联系与反馈模块。
- 自动清理旧版 Webhook、爱快连接、Docker 授权记录及旧版 OAuth 会话目录；包含已移除步骤的计划会暂停并提示编辑。
- 重构移动端优先界面：底部导航、底部操作面板、全屏编辑、触控优化、深色模式、执行中自动刷新。
- 新增 `scripts/build-fpk.sh`、`scripts/verify-fpk.py`、`scripts/smoke-test.py` 与 GitHub Actions workflow artifact 构建。
- 仅构建 x86_64 平台 FPK；不创建 Release、不发布软件包。
