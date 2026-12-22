<p align="center">
  <img src="./assets/readme/routes.svg" width="100%" alt="Clash Verge Rev · 按规则将连接分流到代理、直连或拦截">
</p>

<p align="center">跨平台代理客户端，支持系统代理、TUN 模式和跨设备订阅同步</p>

<p align="center"><a href="https://github.com/ra1nyxin/clash-verge-rev/releases"><strong>下载安装包 ↗</strong></a>　·　<a href="#快速开始">快速开始</a>　·　<a href="#同步与备份">同步与备份</a></p>

## 快速开始

1. **安装**　按系统和处理器架构选择安装包
2. **导入**　在「订阅」页粘贴链接，导入并选中订阅
3. **连接**　选好代理节点，在首页开启系统代理或虚拟网卡模式

| Windows | macOS | Linux |
| :--- | :--- | :--- |
| x64、ARM64 | Intel、ARM64 | x64、ARM64、ARMv7 |

**更新**　在「设置 → Verge 高级设置」点击「检查更新」，应用会从对应的构建仓库获取新版本。

## 同步与备份

**订阅配置同步**　在「设置 → Verge 高级设置 → 订阅配置同步」绑定 GitHub Token（只需 `gist` 权限），设置同步密码。换机时使用同一 GitHub 账号和同步密码。

**备份与恢复**　在「备份设置」中选择本地 ZIP 或 WebDAV，手动备份和恢复数据。

| 数据类型 | 订阅配置同步 | 备份与恢复 |
| :--- | :---: | :---: |
| 订阅链接及顺序 | ✓ | ✓ |
| 本地订阅文件 | ✓ | ✓ |
| 覆写配置及脚本 | ✓ | ✓ |
| 下载的远程订阅文件 | — | ✓ |
| 应用设置 | — | ✓ |

> **注意**　开启订阅配置同步后，本地 ZIP 和 WebDAV 只备份和恢复应用设置，避免旧备份覆盖已同步的订阅配置。

配置加密保存在 Gist，启动应用或修改订阅配置时自动同步。其他设备可点「立即同步」获取更新。发生冲突时，可保留本机或云端版本，也可稍后决定。

## 连接与规则

- **分流规则**　在「连接」页按 TCP 或 UDP 筛选，从连接详情添加规则，对新连接生效
- **DNS**　按订阅设置 DNS 覆写，TUN DNS 模式默认为 Auto
- **节点测速**　默认关闭自动测速，可手动测速，或通过 Merge、Script 覆写开启

## 本地开发

安装 [Tauri 所需的系统依赖](https://tauri.app/start/prerequisites/) 后，在项目根目录执行

```shell
corepack enable
pnpm install
pnpm run prebuild
pnpm dev
```

如需以无特权 Sidecar 模式启动，将最后一行换成 `pnpm dev:sidecar`。

### 常用命令

| 命令 | 用途 |
| :--- | :--- |
| `pnpm lint` | 检查前端代码规范 |
| `pnpm typecheck` | 检查 TypeScript 类型 |
| `pnpm test` | 运行前端测试 |
| `pnpm build` | 构建桌面应用 |

> **系统服务**　仅在需要安装或更新共享服务时运行 `pnpm dev:service --replace-system-service`。该操作可能替换已安装客户端使用的服务。

[GPL-3.0](./LICENSE)
