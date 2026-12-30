# 签名后的一次性安装验收

当前未签名候选版无法执行本项。请先准备同一发布证书签名且有可信时间戳的两个 SmoothDeck 构建。若此前没有签名版，可在发行前签名并保留一份较早的候选版作为前身。旧程序的产品版本必须更低，两份文件的摘要必须不同。本项测试安装工具管理的升级路径。0.3 便携配置迁移还应按 [变更记录](../../CHANGELOG.md) 在副本上复查。

1. 新建无个人数据的 Windows 11 x64 交互式虚拟机，使用普通账户与干净的默认配置。创建可回滚快照，使用 Python 3.11+ 与 64 位 PowerShell 7.2+。关闭所有 SmoothDeck 进程，确保没有同名启动值、已安装目录、残留备份或配置覆盖。不要为满足前提删除真实用户文件。
2. 按 [安装说明](../../docs/INSTALLATION.md) 从可信渠道核对包及程序。保持目录结构，使用待发版本对应的管理脚本，不要在采集后改写脚本换行或内容。把新旧程序及证据目录放在安装和配置目录之外。
3. 从解压目录运行。命令会实际写入当前用户的安装目录和默认配置，并用 `--try` 启动新程序一次。

```powershell
$exe = '.\target\release\smoothdeck.exe'
$old = 'C:\signed-previous\smoothdeck.exe'
$pin = Read-Host 'Publisher certificate SHA-256'
$newSha = Read-Host 'New EXE SHA-256'
$oldSha = Read-Host 'Previous EXE SHA-256'
python tests/windows/lifecycle.py --disposable-vm --exercise-install $exe $old .\evidence\lifecycle --publisher-sha256 $pin --sha256 $newSha --previous-sha256 $oldSha
```

按顺序检查两份签名、安装旧版、写入合成 v1 布局及用户文件、独立备份、错误摘要拒绝、升级、试用并迁移至 v2、程序及配置回滚、再次升级和卸载。每步读取磁盘、原生桌面与启动项。程序退出后必须恢复原状态。验证卸载保留配置，确认回滚前另存升级后的布局。实际开机启动项的启停和移除需在额外的干净快照中单独复查。本脚本不会主动设置开机启动。

成功或失败后都应保存本轮日志再还原虚拟机。脚本不会尝试清除残留安装和备份，避免破坏现场。不要上传含个人数据的完整配置。离线复核需要本次 EXE、原样的管理脚本及 `lifecycle\steps.jsonl`、`lifecycle\trial\observations.jsonl`。版本必须与待复核目标完全一致。

```powershell
python tests/windows/lifecycle_evidence.py $exe .\evidence\lifecycle --publisher-sha256 $pin --version 1.0.0
```

离线检查只验证记录之间的一致性。最终发布检查会在 Windows 上重新检查签名、版本和程序摘要。任一程序重签后应重新运行相关测试。
