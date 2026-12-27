# 更新记录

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
