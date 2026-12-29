# 维护手册

## 日常命令

在仓库根目录运行 `python scripts/queue_tasks.py list` 查看全部任务，`next` 选人工或受监督开发任务，`auto` 只选当前阶段的 L1 单文件新测试，`check` 校验清单。无候选返回空。任务按依赖拓扑顺序录入。每周维护者核对 blocked、review、失败运行和性能记录。工单只用于收集需求，不直接作为模型输入。

ready → review → done。blocked 和 review 必须包含 evidence。依赖有待验收项时不能结单。自动 PR 中 done 表示合并后的状态，拒绝 PR 时主分支不变。同一 main 提交定时生成累计三次后自动暂停，手动运行可继续。连续失败三次后由维护者改为 blocked 并记录日志链接。L0 文档、L1 测试、L2 交互、L3 数据/系统接口、L4 接管/权限/发布。本阶段所有 PR 仍由人批准，禁止直接推送 main。

## 接手与验收

先执行 `python scripts/queue_tasks.py report` 查看当前阶段，或用 `report --json` 取得可解析的快照。两个命令都只读本地清单。以下字段可用来决定下一步。

|字段|如何使用|
|---|---|
|`stage`、`counts`|仅统计最早的未完成阶段。全部完成时阶段为空。|
|`eligible`、`next`|列出依赖已完成的 ready 项，按优先级及清单顺序排列，第一项即 next。|
|`auto`|当前可交给无人值守流程的首个 L1 新测试。为空时停止生成，其他风险级别仍可受监督开发。|
|`reviewable`|指向依赖已完成的待验收项。查阅对应任务的 evidence，结合目标平台和退出条件核对实际证据。|
|`blocked`、`waiting`|分别显示显式阻塞证据和未满足的直接依赖。前置任务验收后重新生成报告。|

若 next 为空，先查 reviewable 和 blocked。若尚缺 Windows 11 证据，沿[验收手册](../tests/windows/README.md)保存结果。通过交叉编译与在 Wine 下执行单元测试只能提供部分证据。审核前保留对应的 review 状态。

待验收项较多时，用 `python scripts/queue_tasks.py review-plan` 分批查看风险、范围、前置任务、验收条件和已有证据。首批与 report 的 `reviewable` 一致。后续批次假设前面每批全部获准，适合安排复查顺序。用 `review-plan --json` 可取得当前阶段 `stage`、按顺序排列的 `groups` 和即使复核完仍有依赖未满足的 `waiting`。所有批次都限于当前阶段的 review 项，命令不会修改清单或批准任何任务。部分通过或发现问题时，根据实际清单重新生成计划。

## 候选文件的写入与恢复

`install` 检查清单中的唯一目标、当前分配、UTF-8、长度和目录，使用独占创建写入新测试。已有文件、重定向目录、失效 ID 或重叠的新测试分配会被拒绝。清单使用同目录临时文件替换，替换前核对原始内容。写入失败时，仅在确认候选仍属于本次操作且内容没有被别人改过时清理它。

测试文件和清单是两个独立文件，进程被强制终止时可能只写完其中一个。重试前用 `git status --short`、`git diff -- .agent/tasks.json` 和 `report` 核对当前状态。保留有人工改动的文件，用新的干净检出重新验证候选。内容检查无法保证生成代码安全，仍需隔离验证和人工审阅。

## GitHub 启用顺序

1. 合并至 main，启用 Actions。先确认 Build SmoothDeck 的 verify (ubuntu-latest) 与 verify (windows-latest) 成功。为 main 配置 ruleset，要求 PR、上述两个状态检查、代码所有者批准、推新提交后撤销旧批准，禁止强推。确认 CODEOWNERS 指向有写权限且可独立审核的账号。个人仓库须避免作者成为唯一可批准者。
2. 默认每天 04:23 UTC 及手动触发 Roadmap maintenance。不开任何开关时只写 Actions 摘要。并发组串行，已有 maintenance/ PR 则暂停生成。首次用手动运行检查计划。
3. 仅在可信 main 上启用模型。设置 Actions secret OPENAI_API_KEY，配置模型用量上限，再设置变量 MAINTENANCE_ENABLED=true。每次运行最多一次模型会话（一个 Codex 会话可消耗多次 API 请求），超时 15 分钟。只读生成，输出 proposal.rs 保留七天。单独的只读权限 Linux runner 运行候选测试，无发布凭据。下载候选前先检查 verify 结果。在干净分支运行 `python scripts/queue_tasks.py auto`，把输出中的 id 传给 `python scripts/queue_tasks.py install <ID> /path/to/proposal.rs`，再执行统一验证。ID 必须仍为当前 auto 结果。
4. 可选 PR 交付：创建 maintenance-pr 环境，只允许受保护的 main，在该环境保存短期细粒度 MAINTENANCE_TOKEN，仅限本仓库 Contents 与 Pull requests 读写，不授予 Workflows 或管理员权限。设置变量 MAINTENANCE_PR=true。使用独立身份使 PR 能触发正常 CI。发布任务从原始提交重建变更，仅复制指定文件并推进清单，不执行生成代码。main 已变化则拒绝推送。检查 PR 中的断言、生成内容与状态再批准。不要将写入令牌提供给模型或测试。
5. 两个开关改为 false 并取消在途运行即可停机。撤销令牌、关闭未合并 PR，已合并问题使用 revert PR 一并恢复清单。模型不可用时手工执行 next，保留原有 CI。

计划执行依赖 GitHub 默认分支及服务可用性。此设计不向外部模型发送 Issue、PR 评论或用户配置。开启模型会允许其读取仓库源码，启用前确认代码共享范围。自动合并、真实桌面故障注入、自动发版均不属于此调度器。

## 桌面证据交接

收到一次候选构建的虚拟机记录后，先用 `python scripts/review_evidence.py <exe> <目录>` 离线复核。独立输出目录的参数见[整组记录](../tests/windows/README.md#同一程序的整组记录)。保留返回码和脱敏 JSON，结合 `python scripts/queue_tasks.py report --json` 查找可以交给维护者验收的任务。缺少哪组证据就单独补测该组，换过 EXE 则重新采集与该程序对应的记录。脚本不会修改任务状态。手工操作、电源和 GPU 测试、跨机器迁移以及真实桌面可用性仍由维护者结合记录逐项判断。
