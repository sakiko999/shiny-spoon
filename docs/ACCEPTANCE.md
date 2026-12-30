# 统一验收记录

工具面向负责验收的维护者。使用同一个 EXE 和同一套验收脚本。新构建、重签或更换测试条件后，重新创建独立批次。建议把验收目录放在虚拟机快照之外。验收包、原始日志、截图和发布包分开保管。

## 建立批次

在包含 Cargo.toml 的验收包根目录使用 64 位 Python 3.11 以上版本与 PowerShell 7.2 以上版本。以下命令只建立空记录，不会启动 EXE。

```powershell
$exe = '.\target\release\smoothdeck.exe'
$review = 'D:\SmoothDeck-evidence\round-01'
python scripts/acceptance.py init $exe $review
$env:SMOOTHDECK_REVIEW_ID = (Get-Content -LiteralPath "$review\acceptance.json" -Raw | ConvertFrom-Json).reviewId
python scripts/acceptance.py status $exe $review
```

- 未签名的 RC 可以演练大部分流程。真正验收签名文件时，在新目录执行 `init`，额外传入 `--publisher-sha256` 和从可信渠道取得的签名证书 SHA-256。未绑定发布者的批次无法收录正式安装验收。
- 多台测试机只需使用相同程序和工具，并在**各自执行测试的终端中**设置同一个 `SMOOTHDECK_REVIEW_ID`。该值为 32 位小写十六进制编号。确保系统时间准确，回滚快照后重设本次编号。无需写系统环境变量。
- 旧的单项脚本仍可独立运行。不含本轮编号、时间早于初始化、使用不同程序、来自模拟器或缺少原始测量的日志无法导入本轮。开始不需要签名服务，也不会对用户桌面执行定时操作。

## 验收前检查

收集日志前，在每台 VM 的实际测试终端中执行对应的只读检查。`--scenario` 可取 `trial` 或下表中的任一组名。`--session` 会将本机程序和当前终端的编号与批次文件比对。跨机测试可提供包含同一份 `acceptance.json` 的目录，无需复制其他附件。

```powershell
python scripts/preflight.py $exe --scenario recovery --session $review
python scripts/preflight.py $exe --scenario display --session $review
python scripts/preflight.py $exe --scenario lifecycle --session $review --previous 'D:\signed-old\smoothdeck.exe'
```

命令不会启动程序或 PowerShell，不能确认快照可恢复、电源策略、签名可信度或外接显示器能否热拔插。`certificatePair` 只检查不同文件和嵌入证书表，`publisher` 只检查批次已绑定证书指纹，`powershell` 只检查能找到 `pwsh`。版本与签名由正式安装工具进一步检查。`evidence` 始终为 `false`，请另行保存测试数据。

## 收集原始记录

按 [Windows 验收步骤](../tests/windows/README.md) 先试用，再分批执行。每项完成后保存整个原始输出供复查。下表给出传给 `collect` 的**源目录**。若需要移动日志，保持文件名、子目录和原始字节不变。

| 组名 | 场景与源目录内容 |
|---|---|
| recovery | recovery.py 输出根目录，含试用、退出、恢复和三种异常的六个子目录 |
| session | session.py 输出根目录，含 `session/observations.jsonl` |
| display | display.py 输出根目录，含 `display/observations.jsonl` |
| shortcut | shortcut.py 输出根目录，含快捷键及占用冲突两份记录 |
| performance | [默认基线](performance/README.md) 的输出目录，含 `samples.json` |
| workspace | [工作空间](WORKSPACES.md) 双屏实测、热拔插和失败回滚，含 `workspace.json`，不能使用 `--simulation` |
| soak | [24 小时实测](performance/SOAK.md) 的输出目录，含 `samples.jsonl` 和 `quit/observations.jsonl` |
| lifecycle | [签名后安装](../tests/windows/lifecycle.md) 的输出目录，含 `steps.jsonl` 和 `trial/observations.jsonl` |

```powershell
python scripts/acceptance.py collect $exe $review recovery 'D:\Logs\recovery-run'
python scripts/acceptance.py collect $exe $review performance 'D:\Logs\benchmark'
python scripts/acceptance.py status $exe $review
```

每次只收录一组。24 小时的全部样本必须落在本次进程隔离检查通过之后、进程退出之前。升级试用必须在升级完成后开始，并在迁移核对前结束。即便摘要相同，关联记录错开测试阶段时也会拒绝导入。程序先在临时目录验证，再把通过的固定文件集合放到 `checks\<组名>`。不复制应用配置或用户素材，已有记录不会被替换。原始窗口和性能日志仍可能含进程号、显示设备和硬件信息，仅供内部审核。`status` 会再次读取全部原始数据并显示 `incomplete`。验证失败或不完整时返回 1。

## 人工交互检查

`init` 列出十二组检查。依次查看 [桌面与故障清单](../tests/windows/README.md)、[页面总览](../tests/windows/overview.md)、[外观与无障碍](../tests/windows/appearance.md)、[卡片](../tests/windows/cards.md)、[工作空间](WORKSPACES.md)、[安装](INSTALLATION.md)和[稳定性](performance/SOAK.md)。记录测试者代号、实际 Windows build、操作、结果和原始证据。宜使用测试账户与合成内容。

```powershell
$item = Read-Host 'Item ID from manualItems'
$result = Read-Host 'Observed result (pass or fail)'
$tester = Read-Host 'Tester alias'
$build = Read-Host 'Windows build used for this observation'
$note = Read-Host 'What was exercised and observed'
$file = Read-Host 'Path to a retained log or screenshot'
python scripts/acceptance.py record $exe $review $item --result $result --tester $tester --build $build --note $note --attachment $file
```

附件只记录 SHA-256，需另行保留原件供审核。失败会保留并阻止整组通过。重新验收时保留原批次和复现说明。`status` 不显示测试者、手写说明和原始路径。所有组通过后才生成整批证据摘要。人工填写的记录和日志摘要只能用于发现不一致，不能证明身份或代替维护者复核。

## 本地验收总览

打开验收包根目录的 `REVIEW.html`。点击“首次试用”阅读 `docs/GUIDE.html`，可直接跳转到各测试的具体步骤。手册无需网络或 Markdown 阅读器，可用 Ctrl+F 搜索、Ctrl+P 打印。原始文档与命令行参数一同保留。页面只展示打包时的快照，筛选在本地完成。任务编号可展开查看验收标准、开发记录、依赖和相关检查。点击“当前可复核”的数量可直接筛选本批任务。状态、审核顺序和可自动领取项取自 `.agent/tasks.json` 与相同的队列判定逻辑。

在有记录的目录旁重新生成报告时，建议将新 HTML 存放在验收包根目录，保持文档相对链接可用。文件名必须尚未被占用。省略 `--output` 时输出机器可读的 JSON。

```powershell
python scripts/review_report.py $exe --session $review --output .\REVIEW-updated.html
```

更新报告只统计通过复核的分组和人工项。任务状态仍由维护者在代码评审时决定。列表中的开发记录属于对应提交，可能早于该版的完整 CI 验证。点击阻塞任务查看未满足的条件。
