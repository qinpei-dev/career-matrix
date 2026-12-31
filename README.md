# CareerMatrix 3.0

在 Windows 本机整理 BOSS 直聘和实习僧岗位。Rust + Tauri 2 工作台与命令行共用 SQLite 队列，支持条件筛选、简历对照、开场白草稿和面试登记。桌面端可独立使用，无需配置模型密钥。

## 开始使用

Windows 11 x64 需要 WebView2、Rust MSVC、Visual Studio C++ 构建工具和 Windows SDK。下载当前分支后，在项目根目录运行以下命令。

```powershell
cargo build --locked --bins --manifest-path desktop/Cargo.toml
Start-Process -FilePath .\desktop\target\debug\careermatrix.exe
```

填写目标、城市和关键词，在内置浏览器本人登录。选择平台和数量后点击「查找岗位」。每批每站最多查看 3 个详情，间隔至少 150 秒。关闭工作台窗口释放主 WebView，已排队任务仍可运行。在任务面板暂停或取消，托盘菜单可退出。

### 让本机助手查询

桌面服务运行时，在项目根目录执行以下命令。先查看登录缓存，按返回的任务编号读取进度。

```powershell
$cm = '.\desktop\target\debug\cm.exe'
& $cm login
$job = & $cm jobs run --live --site all --limit 10 --target 'AI Agent 开发实习' --city 成都 --keywords 'Agent,RAG,Python' | ConvertFrom-Json
& $cm jobs status $job.request_id
```

- 数量上限统计已检查的详情。岗位不符合条件、页面变化或平台验证都会影响最终入库数。登录失效或需要验证时请本人处理。
- 「招呼与回复」支持手动草稿，也可为当前会话开启 30 分钟有限自动问候。开启后可实际发送一次首次招呼并回复一次纯问候。涉及实质性沟通、联系方式、约面或投递时转人工。
- 本地数据包含求职资料、消息预览和历史记录，SQLite 默认未加密。分发时只使用打包脚本生成的干净压缩包。

[桌面使用指南](docs/quickstart-v3.md) · [CLI 和 MCP](docs/compact-cli.md) · [可选浏览器侧栏](docs/outreach.md) · [MIT](LICENSE)

## 开发与验证

导入 PDF 简历和运行完整测试需要 Python 3.12 或 3.13，并在应用调用的 Python 环境安装 PyMuPDF。

```powershell
python -m pip install --only-binary=:all: PyMuPDF==1.28.0
cargo test --locked --manifest-path desktop/Cargo.toml
cargo test --locked --manifest-path native_host/bridge/Cargo.toml
$tests = Get-ChildItem desktop/src/*.test.cjs,extension/tests/*.test.js,scripts/conversation.test.js
node --test $tests.FullName
python scripts/portable_v3.py
```

可选 Ego Lite 登录检测使用 `python scripts/ego_status.py "已有任务空间名"`。只检查该空间当前页，不导航或接管。它与桌面 WebView2 的登录状态独立。

旧版 FastAPI、Next.js 和 PostgreSQL 简历分析流程见 [Web 工作台](docs/web-workspace.md)。桌面版不依赖 Docker。
