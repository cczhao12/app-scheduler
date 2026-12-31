# 更新记录

## 0.3.2

- 修复飞牛授权启动应用被 `fnos-cli 0.7.0` 依赖守卫误拦的问题：官方 CLI 只要看到 `dependencyApps` 非空就直接报错退出，即使 `nodejs` / `python` 等运行库依赖已全部安装且 `isInstalled=true`、`isMatch=true`（这类 `nostart` 运行库在 `installedAppInfo` 中的状态字段可能让原守卫误判）。
- 启动策略改为「原 CLI 优先 + 仅依赖守卫兜底」：先照常执行 `fnos-cli app start --yes`，普通成功路径与非守卫失败行为不变；仅当明确收到 CLI 的依赖守卫拒绝（该错误发生在发送 `start/start` 之前，不会重复启动）时进入兜底。
- 兜底流程只读 `fnos-cli` 会话中的访问令牌（与设备访问码 `accessCode`），不写会话文件；通过飞牛原生 HTTPS 接口 `/ogh/ac/h/app-center/v1/start/check` 按依赖语义自检：
  - 放行条件：`dependencyApps` 为空，或每项均满足 `isInstalled=true`、顶层 `isMatch=true`、`canInstall!=true`，且未返回处于停止状态（`installedAppInfo.status` 非 `nostart`/`running`）的可运行依赖；`isSystemVersionMatch=false` 或返回结构异常一律不放行。
  - 满足时向 `/ogh/ac/h/app-center/v1/start/start` 发送与官方 CLI 完全一致的请求体（含 `ignoreDependencies: true`，不连带改动依赖运行库），随后轮询应用状态直至确认 `running`（最多 60 秒），成功消息为「依赖检查通过，已直接启动并确认运行中」。
  - 遇到 HTTP 401（或响应码 `401`）时调用官方 `fnos-cli login --refresh` 刷新会话并重读令牌重试一次；超时或网络中断不盲目重发启动请求。调度器从不写 `scheduler.json`，令牌续期、轮换与刷新锁仍由 `fnos-cli` 负责。
  - 若依赖确实缺失、版本不符、需重新安装，或存在已停止的普通应用依赖，仍返回「飞牛要求先在应用中心处理应用依赖，请在应用中心检查依赖并启动」。
- `tls_insecure`（允许自签名证书）直连通过现有 `ureq`（内置 `rustls`）实现，未新增第三方依赖；包内 ELF 数量、`fnos-cli 0.7.0` 固定哈希与包权限（非 root 运行）保持不变。
- 补充依赖语义判定、QwenPaw 形态依赖放行、未满足依赖交回应用中心、401 刷新重试与二次 401 放弃、非守卫错误不进入直连等单元与本地模拟集成测试。

## 0.3.1

修复飞牛授权地址被误判的问题。

- 去掉「本机 UDP 绑定」探测：飞牛应用运行在沙箱/独立网络环境时，NAS 的局域网地址不一定绑定在应用进程内，导致合法地址（如 `https://192.168.6.4:36354`）被拒绝。现在只校验协议、主机形态、地址范围和端口，任意端口的 NAS 局域网 HTTPS 地址均可通过。
- 授权地址校验改为按原因给出具体提示：非 HTTPS、包含路径/参数/账号、使用域名或 localhost、回环地址、`0.0.0.0`/`::`、链路本地地址、组播地址、无效端口，失败时可直接看出要改哪里。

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
