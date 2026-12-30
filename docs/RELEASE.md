# 1.0 发布验收

当前交付范围为 **1.0.0-rc.1 候选程序、复核工具和使用说明**。Windows 11 桌面真机或交互式虚拟机验收、正式签名和维护者放行另行安排。RELEASE-001 保持阻塞。候选分支不得直接创建正式标签或把未签名构建标为正式版。

## 交付顺序

1. 核对候选源码、任务范围和同一提交的双平台 CI 结果。在隔离环境先核对程序摘要和版本，按[试用指南](VM_REVIEW.md)运行无桌面副作用的 CLI 检查，再用 `--try`。候选阶段可演练验收、定位问题并修改代码。
2. 审核并冻结正式版本源文件，确认版本字符串不再含预发布后缀，重跑双平台验证。由授权人员通过受信签名服务对最终 Windows x64 EXE 做带时间戳的 Authenticode 签名。保留签名前后的 SHA-256、证书指纹、源码提交、构建编号和签名回执。不要提交私钥、口令或服务令牌。
3. 对**最终签名文件**建立[独立验收批次](ACCEPTANCE.md)。执行 [10 个桌面场景](../tests/windows/README.md)、[5 轮性能基线](performance/README.md)和[双屏工作空间](WORKSPACES.md)测试。另用干净快照完成[升级回滚及卸载](../tests/windows/lifecycle.md)和[连续 24 小时运行](performance/SOAK.md)。逐项完成键鼠、辅助功能、资源变化和异常恢复的手动检查。首次交付需提前留存一份相同发布证书签名的较早版本，以验证升级。
4. 维护者复核原始记录、交互证据、剩余风险和发布说明。所有检查都必须针对同一份最终 EXE。重建或重签后建立新批次。拒绝沿用旧版本、模拟器、演练和不完整记录。
5. 保留审批、最终包清单和独立校验值。发布权限只用于经维护者批准的同一份已签名包。托管平台保存的常规构建工件不含正式签名。构建流程没有发布或覆盖既有附件的权限。

## 不可跳过的故障处理

桌面或工作区恢复失败时，停止后续场景，保留日志和原配置。使用原程序和原来的 SMOOTHDECK_HOME，按[恢复说明](../tests/windows/README.md)处理并还原虚拟机快照。线上出现需要回退的问题时暂停分发，告知用户使用[上一版本和备份](INSTALLATION.md)。修复候选版必须重新编译、复核和签名。

## 分工

Agent 可以整理包、检查程序资源与证据、定位失败和提交修复。验收人员在受控环境中执行真实操作并保存原始记录。签名服务和发布者核对签名身份、批准记录与最终附件。自动结果不能更新人工结论、合并代码或代发版本。

## 生成和核对候选制品

开发者先把工作区切到指定运行对应的干净提交。确认 GitHub 上 Linux 和 Windows 两个检查均为成功。在仓库根目录使用 Python 3.11 以上和已登录的 GitHub CLI，选择仓库外尚不存在的输出目录。

```powershell
$run = Read-Host 'GitHub build run ID'
python scripts/build_provenance.py $run D:\review\unsigned
```

命令检查仓库、工作流路径、提交、运行尝试次数、两个验证步骤及 GitHub 提供的 ZIP 摘要。它保留原始 `github-artifact.zip`，按固定文件名读取并比对 EXE 校验值，记录在 `BUILD.json`。文件中的任务编号和摘要可与 Actions 页面交叉核对。GitHub 有保留期限，请保留原始归档和来自独立受信渠道的记录。自报的 BUILD.json 不能证明发布者身份。

使用 `python scripts/release_gate.py D:\review\unsigned\smoothdeck.exe` 可查看当前缺项。候选版应当返回非零。`resources` 检查 x64 GUI、版本资源、DPI 和权限清单。`signature` 要求 Windows 11 校验内嵌签名、时间戳和独立取得的证书指纹。`origin` 检查原始 ZIP、干净的源代码提交和签名前后的程序内容，只接受正常签名写入的 PE 校验和、证书目录、对齐空字节与单个尾部证书。`files` 核对程序快照和发行文件范围。`acceptance` 重新读取本批次的全部证据。`roadmap` 要求此前各里程碑已完成，1.0 没有阻塞或待开发项。正式签名前需由维护者复核这些状态，工具不会修改任务清单。只有无预发布后缀的 1.0.0 及后续版本可以通过 `version`。

## 正式签名和复核完成后

在隔离的 Windows 11 x64 环境、正式构建的干净源码目录下，使用 PowerShell 7.2 及以上版本。路径示例中的程序已由受信服务签名。请勿在仓库中保存证据或审批单。

```powershell
$exe = 'D:\review\signed\smoothdeck.exe'
$cert = Read-Host 'Trusted publisher certificate SHA-256'
$artifact = Read-Host 'GitHub artifact ZIP SHA-256 from the verified run'
$inputs = @($exe, '--session', 'D:\review\acceptance', '--publisher-sha256', $cert,
            '--build-dir', 'D:\review\unsigned', '--artifact-sha256', $artifact)
python scripts/release_gate.py @inputs --prepare-approval D:\review\pending.json
```

仅当除 `approval` 外的检查都通过，才会写出状态为 `pending` 的申请。此时退出码 0 只代表生成申请成功，输出仍为 `ok: false`。维护者应检查原始附件、失败与恢复日志、性能变化、源提交、Actions 运行及 SHA-256，核对 `BUILD.json` 的每个字段和签名回执。使用有访问控制、可审计的审批渠道保存身份与决定。JSON 自身不认证人员身份。

同意后，由维护者在独立副本 `approved.json` 中将 `decision` 改为 `approved`、`approvedBy` 填为审阅者标识、`approvedUtc` 填为实际批准时刻的 ISO 8601 UTC 值。审批不得早于最后一项记录，其他字段保持原样。任何输入改变都需再次复核。最后由获授权的发布人员执行以下命令。

```powershell
python scripts/release_gate.py @inputs --approval D:\review\approved.json --package D:\review\SmoothDeck.zip
```

仅在全部通过后新建 ZIP，输出 `packageSha256`。包内限于最终程序、安装管理工具、文档、示例、许可和校验清单。审核者姓名、验收记录、签名前的程序与原始工作目录不会进包。输出已存在时不覆盖。该命令不会上传、打标签或创建 Release。
