# 构建与交付

本项目**不发布** GitHub Release、不推送软件包，也不生成 ARM 包或容器镜像。唯一的安装产物是 x86_64 飞牛 FPK。

## 本地构建

```bash
FNPACK_BIN=/path/to/fnpack bash scripts/build-fpk.sh
```

`build-fpk.sh` 会编译 Rust 服务端，并在 `fn-app-scheduler/app/vendor/fnos-cli/linux-x64` 缺失时调用 `scripts/prepare-fnos-cli.py`，从 GitHub Releases（或 npmmirror 二进制镜像）下载并校验随包的 `fnos-cli 0.7.0`（x86_64 Linux，含 LICENSE 与 THIRD_PARTY_NOTICES.txt）。

产物：

- `dist/fn-app-scheduler-0.3.0.fpk`
- `dist/fn-app-scheduler-0.3.0.fpk.sha256`
- `dist/fpk-audit.json`

`fnpack 1.2.3` 的 Linux amd64 二进制来源与校验值：

- URL：`https://static2.fnnas.com/fnpack/fnpack-1.2.3-linux-amd64`
- SHA-256：`54b97fa7b70968c4d05c79840f5daeff508957d0bb2062fdb0376d00d9615c93`

`fnos-cli 0.7.0` 的来源与校验值（固定在 `scripts/prepare-fnos-cli.py` 中）：

- 归档：`fnos-cli-0.7.0-linux-x64.gz`，大小 `3137899`，SHA-256 `cc5cc62e49a4218ae4a13a07c988fdfa19aedafc3203af310cbaace8982b1902`
- 解包后：大小 `7664856`，SHA-256 `6d4d110cf3aedc0e5d5c6df305de1c0e9b4342547a8f2294fce4e63e135aea38`
- 许可文件：`LICENSE`、`THIRD_PARTY_NOTICES.txt`（固定提交 `6fc25dea4213bc5ef6424511b2fc2621411e5bc3`）

本地 `build-fpk.sh` 不会自动下载 fnpack；GitHub Actions 工作流会下载并强制校验该哈希后调用同一个脚本。

## GitHub Actions

- `.github/workflows/ci.yml`：PR / push 时运行单元测试、静态检查与前端基础校验。
- `.github/workflows/fpk.yml`：`workflow_dispatch` 或 `main` 分支 push 时先执行 `scripts/prepare-fnos-cli.py` 准备 `fnos-cli`，再构建 x86 FPK，执行 `verify-fpk.py`，并上传 `fn-app-scheduler-0.3.0-x86` artifact（保留 14 天）。
- 工作流权限仅 `contents: read`，不创建 Release、不推送 tag、不上传 npm/crates/Docker 镜像。

## 发布前核对

1. `fn-app-scheduler/manifest` 与 `Cargo.toml` 的版本一致。
2. `cargo test --locked --target x86_64-unknown-linux-musl` 全部通过。
3. `python3 scripts/smoke-test.py` 全部通过（开发模式 API、调度执行、Bark 推送、数据迁移）。
4. `scripts/verify-fpk.py` 报告 `ok: true`：`scheduler-server` 与 `fnos-cli` 均为 x86_64 ELF，`scheduler-server` 静态链接，`fnos-cli` 的大小与 SHA-256 与固定值一致，且不含上游个人信息标识。
5. 在目标飞牛 NAS 上手动安装并验证启动、打开界面、完成「设置 → 飞牛授权」、新建计划、立即执行与卸载保留/清理数据。
