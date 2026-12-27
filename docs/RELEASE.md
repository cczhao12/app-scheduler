# 构建与交付

本项目**不发布** GitHub Release、不推送软件包，也不生成 ARM 包或容器镜像。唯一的安装产物是 x86_64 飞牛 FPK。

## 本地构建

```bash
FNPACK_BIN=/path/to/fnpack bash scripts/build-fpk.sh
```

产物：

- `dist/fn-app-scheduler-0.2.0.fpk`
- `dist/fn-app-scheduler-0.2.0.fpk.sha256`
- `dist/fpk-audit.json`

`fnpack 1.2.3` 的 Linux amd64 二进制来源与校验值：

- URL：`https://static2.fnnas.com/fnpack/fnpack-1.2.3-linux-amd64`
- SHA-256：`54b97fa7b70968c4d05c79840f5daeff508957d0bb2062fdb0376d00d9615c93`

本地 `build-fpk.sh` 不会自动下载工具；GitHub Actions 工作流会下载并强制校验该哈希后调用同一个脚本。

## GitHub Actions

- `.github/workflows/ci.yml`：PR / push 时运行单元测试、静态检查与前端基础校验。
- `.github/workflows/fpk.yml`：`workflow_dispatch` 或 `main` 分支 push 时构建 x86 FPK，执行 `verify-fpk.py`，并上传 `fn-app-scheduler-0.2.0-x86` artifact（保留 14 天）。
- 工作流权限仅 `contents: read`，不创建 Release、不推送 tag、不上传 npm/crates/Docker 镜像。

## 发布前核对

1. `fn-app-scheduler/manifest` 与 `Cargo.toml` 的版本一致。
2. `cargo test --locked --target x86_64-unknown-linux-musl` 全部通过。
3. `python3 scripts/smoke-test.py` 全部通过（开发模式 API、调度执行、Bark 推送、数据迁移）。
4. `scripts/verify-fpk.py` 报告 `ok: true`，二进制为 x86_64、静态链接且不含上游个人信息标识。
5. 在目标飞牛 NAS 上手动安装并验证启动、打开界面、新建计划、立即执行与卸载保留/清理数据。
