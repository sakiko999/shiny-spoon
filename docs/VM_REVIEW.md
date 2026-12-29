# SmoothDeck 桌面验收包

仅在可回滚、没有私人数据的 Windows 11 交互式虚拟机中使用。请先创建系统快照，关闭已有 SmoothDeck 实例。使用普通用户、64 位 Python 3.11 以上版本和 PowerShell 7。验收包不需要 Rust 工具链。程序可能来自交叉编译，未承诺数字签名或正式发布。

**不要双击程序。** 无参数启动会进入桌面模式，可能隐藏原生图标和任务栏。以下步骤从解压后的 `SmoothDeck-review` 目录执行。保留子目录结构，尤其是 `.agent`。

## 1. 先检查文件

用可信来源提供的 ZIP 摘要核对压缩包。解压后用下面的 PowerShell 命令核对所含文件。包内摘要只能检查传输完整性，不能证明来源。

```powershell
Get-Content -LiteralPath .\SHA256SUMS | ForEach-Object {
    $hash, $file = $_ -split '  ', 2
    if ((Get-FileHash -Algorithm SHA256 -LiteralPath $file -ErrorAction Stop).Hash -ne $hash) {
        throw "Checksum mismatch for $file"
    }
}
$exe = '.\target\release\smoothdeck.exe'
python scripts/check_release.py $exe
python scripts/queue_tasks.py review-plan
```

确认程序版本、资源和任务批次。包内清单是打包时的快照，实际状态以开发仓库为准。资源或摘要不一致时先停止检查。

## 2. 分阶段试用

第一条命令只在临时配置上运行命令行检查。通过后再单独执行第二条。第二条启动试用界面，检查原生任务栏、图标和工作区，随后退出。

```powershell
python scripts/check_cli.py $exe
python tests/windows/trial.py --disposable-vm $exe
```

试用异常时先保留脱敏记录，回滚快照。完整接管、进程终止、Explorer 重启、锁屏、混合 DPI 和快捷键测试见 [Windows 11 桌面验收](../tests/windows/README.md)。根据场景单独选择，接管测试会改变测试桌面。性能预热和五轮采样见[性能手册](performance/README.md)。

## 3. 离线复核

同一 EXE 的十个场景和五轮性能记录可以分目录保存。下例中请替换各路径，保留原始记录，换用其他 EXE 后重新采集。

```powershell
python scripts/review_evidence.py $exe C:\VMLogs\recovery-run `
  --session C:\VMLogs\session-run --display C:\VMLogs\display-run `
  --shortcut C:\VMLogs\shortcut-run --samples C:\VMLogs\benchmark\samples.json
```

退出码 1 时查看 `incomplete`。退出码 0 仅表示记录符合一致性要求。请另外核对实际画面、键鼠、电池、GPU 和系统构建号。只交回脱敏摘要、复现步骤和必要的遮盖截图。不要分享整个配置、应用清单、原始日志或磁盘快照。
