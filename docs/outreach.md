# 可选的 Edge / Chrome 侧栏

桌面内置 WebView2 和浏览器扩展各自登录。仅使用桌面版时可以跳过本页。

1. 在扩展管理页启用开发者模式，加载仓库中的 extension 目录，复制扩展 ID。
2. 构建 Native Messaging 连接器。如需注册，运行下列命令，选择 Edge 或 Chrome。注册会写入当前用户的浏览器配置。
3. 点击扩展图标打开侧栏。按需开启巡检，遇到登录或验证请本人处理。关闭侧栏前主动暂停。消息仅供预览，发送、投递和回执均由本人在原平台核实。

```powershell
cargo build --release --locked --manifest-path native_host/bridge/Cargo.toml
.\scripts\register-browser.ps1 -Browser Edge -ExtensionId '替换为实际扩展ID'
```

卸载时使用同一条注册命令并追加 `-Uninstall`。该适配器使用源码目录的数据库，与独立解压的便携版数据分开。
