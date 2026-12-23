<p align="center">
  <img src="./assets/readme/routes.svg" width="100%" alt="Clash Verge Rev 精简版 · 按规则将连接分流到代理、直连或拦截">
</p>

<p align="center"><a href="https://github.com/clash-verge-rev/clash-verge-rev">Clash Verge Rev</a> 自用二改版，减少后台请求<br>新增订阅配置同步、DNS 隐私保护</p>

<p align="center"><a href="https://github.com/ra1nyxin/clash-verge-rev/releases"><strong>下载安装包 ↗</strong></a>　·　<a href="#-快速开始">快速开始</a>　·　<a href="#-同步与备份">同步与备份</a></p>

## 🚀 快速开始

1. **安装**　按系统和处理器架构选择安装包
2. **导入**　在「订阅」页粘贴链接，导入并选中订阅
3. **连接**　选好代理节点，在首页开启系统代理或虚拟网卡模式

| Windows | macOS | Linux |
| :--- | :--- | :--- |
| x64、ARM64 | Intel、ARM64 | x64、ARM64、ARMv7 |

**更新**　在「设置 → Verge 高级设置」点击「检查更新」，应用会从对应的构建仓库获取新版本。

## 🔄 同步与备份

**订阅配置同步**　在「设置 → Verge 高级设置 → 订阅配置同步」绑定 GitHub Token（只需 `gist` 权限），设置同步密码。换机时使用同一 GitHub 账号和同步密码。

**备份与恢复**　在「备份设置」中选择本地 ZIP 或 WebDAV，手动备份和恢复数据。

<table>
  <thead>
    <tr>
      <th align="left">数据类型</th>
      <th>☁️ 同步</th>
      <th>📦 备份</th>
    </tr>
  </thead>
  <tbody>
    <tr>
      <td>订阅链接及顺序</td>
      <td align="center">✅</td>
      <td align="center" rowspan="4">仅限<br><strong>未绑定时</strong></td>
    </tr>
    <tr><td>本地订阅文件</td><td align="center">✅</td></tr>
    <tr><td>覆写配置及脚本</td><td align="center">✅</td></tr>
    <tr><td>远程订阅原文件</td><td align="center">—</td></tr>
    <tr><td>应用设置</td><td align="center">—</td><td align="center">✅</td></tr>
  </tbody>
</table>

> 绑定 Gist 后，本地 ZIP 和 WebDAV 只备份和恢复应用设置。

配置加密保存在 Gist，启动应用或修改订阅配置时自动同步。其他设备可点「立即同步」获取更新。发生冲突时，可保留本机或云端版本，也可稍后决定。

## 🧭 连接与规则

- **分流规则**　在「连接」页按 TCP 或 UDP 筛选，从连接详情添加规则，对新连接生效
- **DNS 隐私保护**　在「设置 → DNS 隐私保护」检查 DNS 加密与接管情况，预览改动后可按订阅优化
- **DNS 覆写**　可按订阅设置，TUN DNS 模式默认为 Auto
- **节点测速**　默认关闭自动测速，可手动测速，或通过 Merge、Script 覆写开启

## 🛠️ 本地开发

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
