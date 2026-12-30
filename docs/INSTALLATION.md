# 当前用户安装与退回

**当前未签名的 RC 供隔离试用。正式安装工具会拒绝它。** 使用 [虚拟机验收指南](VM_REVIEW.md) 运行便携版。下文适用于收到经过签名并附可信摘要的发行包之后，不能用测试文件代替发布证书。

## 前提

- Windows 11 x64，普通用户，64 位 PowerShell 7.2 以上。工具不下载文件，也不会启动安装的程序。Windows 验证证书链和撤销状态时可能访问系统信任服务。
- 从维护者独立可信渠道核对发行包的 SHA-256，并取得 **EXE 的 SHA-256** 和 **签名者叶证书 DER 的 SHA-256**。三个值各有用途。不要用包内自报摘要建立信任，也不要关闭系统执行策略。保留发行目录的 `docs/licenses` 和 `packaging`。
- 关闭所有 SmoothDeck 实例，包括监护进程。如果存在 `native_shell_state.json`，用原版本和原配置执行 `--restore` 后确认桌面已恢复。若存在 `workspace-state.json`，明确选择 `--workspace-restore` 或 `--workspace-keep`。待处理记录均会阻止修改。
- 使用默认配置目录 `%LOCALAPPDATA%\SmoothDeck`。工具检测到 `SMOOTHDECK_HOME` 时拒绝修改。自定义路径和旧版便携程序不会被接管。先独立保存备份，不要把旧便携目录直接覆盖到安装目录。
- 所有路径必须位于本地固定磁盘，不能经过重解析点。备份可能包含历史布局、应用路径和素材，须妥善保管。预留完整配置副本和暂存程序所需空间。备份最多处理 100000 个目录项，超限或复制不一致时停止。

## 安装和核对

从已验证的发行包目录运行。下面的变量填入可信渠道提供的 64 位十六进制值。每条命令独立运行，遇到错误先检查，不要继续下一步。

```powershell
$tool = '.\packaging\Manage-SmoothDeck.ps1'
$publisher = Read-Host 'Publisher certificate SHA-256'
$expected = Read-Host 'Executable SHA-256'
$package = @{
    Source = '.\target\release\smoothdeck.exe'
    ExpectedSha256 = $expected
    PublisherSha256 = $publisher
}
& $tool -Action Check @package
& $tool -Action Install @package
& $tool -Action Status -PublisherSha256 $publisher
```

`Check` 只核对文件，不管理用户目录。要求带可信时间戳、有效且内嵌的 Authenticode 签名，发布者证书指纹、文件摘要和产品标识都须匹配。`Install` 只接受空缺的目标，程序位于 `%LOCALAPPDATA%\Programs\SmoothDeck\smoothdeck.exe`。安装不会自行注册开机启动或改动 Explorer。首次启动仍建议加 `--try`。请保留安装包及其管理脚本。

## 备份、升级、回滚与卸载

下列操作按需选择。每次改变安装状态前，工具会在 `%LOCALAPPDATA%\SmoothDeck.backups\<id>` 下生成快照。`snapshot.json` 记录是否原本有配置、文件树摘要和大小，`data` 是当时的目录副本。目录名见返回结果 `backup.id`。备份不自动清理，最新一次升级的快照用于恢复配置。每次回滚前还会再做一次快照。

| 意图 | 在 PowerShell 中执行 | 影响 |
|---|---|---|
| 独立备份 | `& $tool -Action Backup -PublisherSha256 $publisher` | 复制并核对配置，保留原程序和原文件 |
| 升级 | `& $tool -Action Upgrade @package` | 在新版本的发行目录重新设置上文变量。只接受相同签名证书和更高版本。只保留上一个程序供回滚 |
| 仅退回程序 | `& $tool -Action Rollback -PublisherSha256 $publisher` | 保留当前配置。确认旧版本可读新配置后再选此项 |
| 退回程序及配置 | `& $tool -Action Rollback -RestoreProfile -PublisherSha256 $publisher` | 恢复升级前的快照。原先没有配置时回到无配置状态。现有配置另存到本次备份 |
| 卸载 | `& $tool -Action Uninstall -PublisherSha256 $publisher` | 删除核对通过的程序、上一版和许可，仅删除精确指向本安装的 SmoothDeck 启动值。个人配置与备份保留 |

安装收据只记录版本、证书和文件摘要等元数据。工具拒绝未知文件、错误发布者、损坏收据、未授权的版本降级和修改过的程序。证书更换需另行验证两个发行包和备份，不能直接热切换信任。

## 中断恢复

正常的文件移动失败会逆序退回。断电、强制结束安装或杀毒软件锁定可能留下 `SmoothDeck.staged`、`SmoothDeck.retired`，以及本次备份中的 `original` 或 `incoming`。这些目录会保留供检查。遇到中断时先停止启动程序，保存全部目录和收据。

1. 确认系统桌面已恢复。原配置目录不存在且备份中有 `original` 时，优先保留并核对该目录。不要把未确认的恢复记录覆盖回正在使用的桌面。
2. 用可信旧发行包的摘要和证书对 `retired` 中的程序运行 `Check`。如果安装目录缺失且旧程序、许可与收据均正确，可将整个旧目录改回 `SmoothDeck`。若两者同时存在，先在隔离环境核验两份。
3. 将未使用的暂存或残留目录移到独立备份位置。运行 `Status` 核对安装，之后再用 `--diagnose` 和 `--try` 检查配置。确认前不要删除备份。

维护者运行 `pwsh -NoProfile -NonInteractive -File scripts/test_install.ps1` 可在临时目录复现拒绝路径和文件交换失败。脚本中的模拟签名只服务于合成文件测试，不能产生发行证据。
