# SmoothDeck 桌面验收包

只在没有私人数据、可回滚的 Windows 11 x64 交互式虚拟机中运行。创建系统快照，关闭所有 SmoothDeck 实例。使用普通用户、64 位 Python 3.11 以上版本和 PowerShell 7.2 以上版本。验收包的离线检查无需 Rust、GitHub 登录或联网。

**不要双击程序。** 无参数启动会接管桌面，可能隐藏原生图标和任务栏。当前候选程序未正式签名，不能作为正式版安装。先核对可信渠道提供的压缩包摘要，不能用包内自报的校验值建立信任。

## 1. 检查压缩包和解压结果

把路径改成实际收到的候选验收 ZIP，使用全新解压目录。下列命令不启动 EXE，也不会更改桌面。

```powershell
$zip = (Resolve-Path -LiteralPath '.\SmoothDeck-1.0.0-rc.1-windows-x64-review.zip').Path
$trusted = (Read-Host 'Review kit ZIP SHA-256').Trim()
if ($trusted -notmatch '^[a-fA-F0-9]{64}$' -or (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $trusted) {
    throw 'Check the independent review kit SHA-256'
}
$dest = Join-Path $env:TEMP ('deck-review-' + [guid]::NewGuid())
Expand-Archive -LiteralPath $zip -DestinationPath $dest -ErrorAction Stop
Set-Location -LiteralPath (Join-Path $dest 'SmoothDeck-review')
$env:PYTHONDONTWRITEBYTECODE = '1'
python -B -I scripts/verify_kit.py $zip --sha256 $trusted --directory .
if ($LASTEXITCODE) { throw 'Use a fresh extraction of the trusted kit' }
$exe = '.\target\release\smoothdeck.exe'
python scripts/check_release.py $exe
if ($LASTEXITCODE) { throw 'Wrong program or Windows resources' }
python scripts/queue_tasks.py review-plan
```

保持 `.agent` 等子目录的结构。检查工具逐个核对文件清单和内容，发现缺项、附加文件、重解析点或改写时拒绝。首次检查要在创建新报告之前运行。ZIP 的 SHA-256、原始 GitHub 制品的 SHA-256 和 EXE 的 SHA-256 是三个值。`BUILD.json` 中 `github-actions` 表示打包时已核对对应的 Windows 和 Linux 构建，`local` 表示未附 CI 来源证明。两者均不能证明 Windows 11 桌面验收通过。

打开根目录的 `REVIEW.html`，查看程序版本、实测项目和任务批次。包内清单是打包时快照，实际状态以开发仓库为准。

## 2. 确认运行条件

先执行只读检查。它不启动 SmoothDeck，也不会操作任务栏或写入验收结论。

```powershell
python scripts/preflight.py $exe --scenario trial
```

`ok` 只描述所选场景当前能检查的条件，`actions` 列出待处理事项。`missing` 还列出其他场景的缺项。`null` 表示未取得信息。首轮试用和性能基线使用单屏，断屏测试需不同缩放比例的多台显示器，工作空间测试需两台显示器。普通用户、解锁会话、正常的 Explorer 和没有遗留进程是共同要求。

## 3. 分阶段试用

第一条命令只在临时配置上运行命令行检查。通过后在单屏虚拟机单独执行第二条。它用 `--try` 启动试用界面，检查原生任务栏、图标和工作区，随后退出。准备收集实测日志时，先[建立独立验收批次](ACCEPTANCE.md)并设置批次编号。

```powershell
python scripts/check_cli.py $exe
python tests/windows/trial.py --disposable-vm $exe
```

试用异常时先保留脱敏记录，回滚快照。完整接管、进程终止、Explorer 重启、锁屏、混合 DPI 和快捷键测试见 [Windows 11 桌面验收](../tests/windows/README.md)。根据场景单独选择，接管测试会改变测试桌面。性能预热和五轮采样见[性能手册](performance/README.md)。

## 4. 离线复核

同一 EXE 的十个场景和五轮性能记录可以分目录保存。下例中请替换各路径，保留原始记录，换用其他 EXE 后重新采集。

```powershell
python scripts/review_evidence.py $exe C:\VMLogs\recovery-run `
  --session C:\VMLogs\session-run --display C:\VMLogs\display-run `
  --shortcut C:\VMLogs\shortcut-run --samples C:\VMLogs\benchmark\samples.json
```

退出码 1 时查看 `incomplete`。退出码 0 仅表示记录符合一致性要求。请另外核对实际画面、键鼠、电池、GPU 和系统构建号。只交回脱敏摘要、复现步骤和必要的遮盖截图。不要分享整个配置、应用清单、原始日志或磁盘快照。

正式复核使用[统一验收记录](ACCEPTANCE.md)核对全部八组测量和十二项交互记录。上面的快速检查仅包含四组桌面场景及性能数据。签名、升级与回滚的前置条件见[发布说明](RELEASE.md)。

## 5. 从源码准备验收包

开发者在干净的候选源码根目录操作。需要 Python 3.11 以上、已登录的 GitHub CLI，Linux 还需 MinGW 的 `x86_64-w64-mingw32-windres`。选择对应提交的成功运行和仓库外新目录。`--github-run` 会重新下载并核对 Windows 原始制品，只有同一提交的验证结果和完全一致的 EXE 才能标为 GitHub 构建。

```powershell
$run = Read-Host 'Successful GitHub build run ID'
$dest = 'D:\candidate'
python scripts/build_provenance.py $run "$dest\Windows-x64"
if ($LASTEXITCODE) { throw 'Check the source revision and the build' }
python scripts/prepare_review.py "$dest\Windows-x64\smoothdeck.exe" "$dest\SmoothDeck-1.0.0-rc.1-windows-x64-review.zip" --github-run $run
```

命令输出验收 ZIP 的独立 SHA-256，请连同原始构建信息分开保存。对于开发中的本地构建，可以省略 `--github-run`，验收页会明确标为本地构建。
