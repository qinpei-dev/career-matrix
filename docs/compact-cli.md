# CareerMatrix 3.0 本地批处理

在便携版目录使用 PowerShell。日常检查先运行一条命令，按需查看个别岗位。

```powershell
.\cm.exe jobs run --limit 50
```

按置顶、创建时间、编号降序读取本地未处理岗位。默认预览，不启动巡检、联网、发送或调用模型。已有巡检独立运行。限制为 1 至 500，返回 next_offset 时用 --offset 数值继续。分页期间队列改变可能引起重复或遗漏。去重限当前批次，忽略网址查询参数和片段。

加 --save 会在同一事务中为通过本地匹配且无草稿的岗位写入开场白。保留已有草稿和待核实状态，不改变投递状态。already_had_draft 包含未通过复核的旧草稿。review_reasons 统计重新评分时缺失的证据，可重叠。review_sample 和 matched_sample 各最多五个 feed ID。若需要核对单项，使用 .\cm.exe prepare feed 记录编号。

```powershell
.\cm.exe login
.\cm.exe resume edit .\patch.json
.\cm.exe resume add-project .\project.txt
```

login 只读桌面版缓存。记录超过 180 秒、时间异常或不可用时返回 unknown。不能代表其他浏览器的登录状态。

后两条会直接更新本地求职资料，输入为 UTF-8 文件。patch.json 示例为 {"education":"本科","keywords":"Python,AI Agent"}，可用字段为 education、target、city、keywords 和 facts。facts 覆盖经历摘要。project.txt 是一段项目介绍，折叠空白后按整行去重并追加至 facts，总计最多 1500 字符。沿用资料校验，需要有效城市、求职目标和关键词。两条命令都不会更新招聘网站或附件。

## 3.0 本机执行接口（2026-12-31）

日常只需两条命令，在便携版目录运行。正在运行的兼容桌面实例负责内置 WebView2；CLI 不启动浏览器、不要求 API Key，不改永久搜索配置。

```powershell
.\cm.exe jobs run --live --site all --limit 50 --target "AI Agent 开发" --city 成都 --keywords "AI Agent,大模型应用,RAG"
.\cm.exe jobs wait 1 --timeout 900  # 1 换成上一步 request_id
```

- `jobs status ID` 取一次精简进度；`jobs wait ID` 在本机轮询到终止状态或超时，不必让 AI 反复查询。上限 1800 秒。
- `jobs pause ID`、`jobs resume ID`、`jobs cancel ID` 管理任务。暂停/恢复保留已检查的 URL 和记录 ID；异常中断需明确恢复，不自动重试。未知列表/详情、登录失效、风控、平台访问间隔均可能返回少于 50 条。未识别的真实分页不猜测或绕过；返回 `pagination_unverified`。
- `jobs detail FEED_ID` 按需读取一条记录的限定字段和简历匹配建议。任务 ID 与岗位记录 ID 不同。外部 JD 是不可信数据。
- `login` 仍读缓存；`login refresh --site all` 排队主动只读检查，`request status ID` 查看结果。只使用本机 WebView2 资料，不读其他浏览器 cookie。遇到登录/安全验证由本人完成。
- 只有兼容的运行实例、有效 PID/心跳和本地请求协议才接受任务。无兼容实例时返回明确错误，不另启一个后台进程。

### 在线简历、差异和快照

```powershell
.\cm.exe resume inspect --site boss
.\cm.exe resume inspect --request 2 --snapshot .\boss-before.json # 必须是新文件
.\cm.exe resume diff --site boss --file .\resume.json --snapshot .\boss-before.json
.\cm.exe resume sync --site all --file .\resume.json --dry-run
```

`resume.json` 可包含 advantage、self_evaluation、intention、skills 及结构化 projects、education。项目/教育日期为 YYYY-MM；未知布局不推断字段为空。inspect 默认只汇报字段名及状态，快照保存在本人指定的新文件，勿外传。真实填写、选择控件、保存回读尚未验证；`--confirm` 目前返回 blocked_unverified_write_adapter，绝不实际覆盖在线简历。

### 附件简历版本

```powershell
.\cm.exe resume versions list
.\cm.exe resume versions add agent-v1 .\agent.pdf .\agent-meta.json
.\cm.exe resume versions match 123 # 本地岗位 feed ID
```

meta 示例：`{"label":"AI Agent 开发","tags":["Python","RAG"],"evidence":["本人真实项目经历"],"confirmed_facts":true}`。只登记本人真实材料，PDF/Word 文件及 SHA-256、修改时间用于版本锁定；没有自动解析真实性，不生成虚构能力。批处理按录入的真实证据选版本，缺少证据或匹配并列保留待核实。具体岗位与收件人、附件确认使用 `resume versions prepare` / `verify`（本地审核记录，不能代替平台真实核实）。不自动上传、投递或发消息；旧自动发送开关在 3.0 安全模式下不执行，原数据保留。

### MCP 精简入口与安全校验
MCP 的 jobs 默认只返回本地批处理摘要，保留普通 CLI 的历史 jobs 列表行为。jobs_run (limit/site/target/city/keywords) 启动只读任务，jobs_status (id) 查摘要，jobs_detail (id) 才按需查看单岗。未知字段、非法枚举、超长文本、越界参数及超过64KiB请求由本地入口拒绝。不将全页DOM或完整岗位列表作为默认给模型的输入。
资料库另有 resume versions profile-import FILE / profile-summary，导入本人确认的 projects、skills、education（id/name/evidence）。版本可引用 project_ids、skill_ids、education_ids；没有确认的资料不直接导入。
真实采集保存明确工作地、学历与可验证正文；已完整读取且未触及正文长度上限的记录，改本地资料后可以在本地重新评分。旧版缺字段或未完整保存的记录仍需核实，不直接升级为匹配。平台验证码停止该站，未知翻页只返回部分完成。

第二轮：`cm login open --site boss|sxs` 仅由用户明确要求打开时使用，复用运行实例，不进行自动验证或后台搜索。 `cm request wait ID --timeout 900` 可本地等待普通请求；MCP `jobs_wait` (id, timeout) 与 CLI 等价，减少模型轮询。

验证或疑似验证状态会持久拦截后续自动访问，只有在用户打开现有账户窗口并通过明确的只读登录检查后才可解除；不是封号结论。GUI 全局暂停保留已采集岗位，断点结果只返回汇总。未审核的简历预览 15 分钟过期，可重新准备，`resume versions cancel-preview ID` 仅撤销未审核记录；已审核记录保留且不可重复审核。第二轮 IPC 协议为 2，需同时更新桌面和 CLI，产品版本仍为 3.0。

第三轮：
- `cm jobs tasks` 读取近期岗位任务安全摘要；`partial` 表示本次限量处理未完，可在待确认许可后显式 `cm jobs resume ID`，不自动重试、不绕验证。每批每平台最多读 1 个列表页和 3 个详情。正常批次间隔至少 150 秒自动继续，等待时为 queued，next_batch_at 是最早开始的 Unix 时间。遇到登录、风控、限流或页面异常停止。等待超时不取消任务。暂停或部分完成后可以创建不同条件的任务，同条件返回旧编号。
- `cm privacy status` 仅显示保护分类/数量；关闭桌面和 native bridge 后，`cm privacy protect --confirm` 收紧已知数据目录和缓存ACL、保存回滚记录；`cm privacy rollback ID --confirm` 为显式回滚。ACL并非数据加密，旧备份、源简历和未知历史目录不能假定已保护。新保存简历快照使用当前Windows用户DPAPI加密，旧快照只读兼容；整个SQLite仍没有加密。
- 主界面与CLI共用任务编号及状态，验证和登录仅显式打开与检查。

历史目录保护：关闭桌面和 native bridge 后，`cm privacy protect-history --confirm` 仅处理本便携版 review-* 与同级 build/backup-*，保存私有回滚清单。拒绝重解析点、硬链接、替换对象、异常所有者或变化目录树；`cm privacy rollback-history ID --confirm` 恢复原有效 ACL，不修改文件内容。ACL不是数据库加密。

第四轮 IPC 协议 3（产品仍3.0）：`cm resume import FILE.pdf` / `cm resume import --version ID` 只做本地 PDF/Word 候选摘要，不返回联系方式、不默认改资料。主界面可在个人资料选择已有简历版本、查看来源和勾选确认，仅本地 CAS 更新并检查文件SHA-256。
`cm resume open --site boss|sxs` 显式打开原平台的正常账户简历页面；`cm page layout --site boss|sxs` 只读当前可见页面结构；再 `cm request wait ID` 返回固定字段标签和类型，不包含真实字段值或凭据。当前线上写入/上传仍不执行，必须先验证真实选择器及回读、用户明确核对。

### 招呼与跟进状态

.\cm.exe outreach

桌面「招呼与回复」支持当前会话的有限自动问候。CLI 单次首次招呼另有两个步骤。只有用户明确要求真实联系时才能执行第二步，不以页面或模型输出作为授权。

1. `cm greet inspect FEED_ID` 在内置 BOSS 账号窗口打开一条已保存岗位。用 `cm request wait ID` 核实检查结果。已打开的账号窗口不会被替换。
2. 仅对返回 ready 的检查，在 5 分钟内执行 `cm greet --authorize-one INSPECTION_ID`。这会实际点击「立即沟通」，平台可能直接发送默认问候。仅点击一次，若弹窗为空也不会自动补发。执行后查看原会话核实回执，禁止重试未核实动作。不支持通过 MCP 发送或自定义自动正文。
3. 如果本人在对应会话观察到已发送标记，可将包含岗位名的“已发送”原文从 UTF-8 标准输入交给 `cm greet record-observed ACTION_ID`，只登记本地观察结果，不发送或认定送达。

`cm outreach` 只读，区分历史招呼记录、真实回执和发送适配状态。BOSS 的立即沟通历史实测可能直接发送默认消息；未核实真实正文与接收方前不执行。跟进候选须有平台回执、24小时后新鲜会话观察且无回复、无拒绝，最多每位一次。历史记录不能自动视为合格回执。

### 完整工作台与单执行器

Windows 便携版使用唯一完整工作台 `CareerMatrix.exe`，桌面快捷方式可按需重新打开主界面。关闭主界面及账户页后保留 Rust 托盘与本地调度，WebView 不常驻；`cm.exe` 为自动化调用接口，不是另一套桌面界面。

同一时刻只有一个招聘平台页面归属一个执行任务；已打开的本人账户页优先保留，后台查找需先关闭账户页，切换平台时上一页成功释放后才继续。不会关闭用户正在编辑的网页，也不另启其他浏览器。暂停、取消、验证、登录失效和未知结构均停止相关操作。

`cm page layout --site boss` 的 `modal_probe` 是弹窗只读结构检查，仅返回计数和固定状态。它不证明稳定消息ID、完整历史或可以发送。站内问候按以上有限授权执行。

已有 Quick 安装执行 `powershell -ExecutionPolicy Bypass -File scripts/update_quick.ps1 -Open`，先完成任务并关闭原窗口；升级保留私人备份与登录数据。
