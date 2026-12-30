# 工作空间

工作空间用于整理已经打开的窗口。托盘菜单 **Workspaces → Preview and apply** 读取本地 JSON，列出将要移动的应用、尺寸、坐标、未运行项和断屏回退。逐页浏览，最后确认才会移动窗口。文件里不能指定启动命令、参数、URL、脚本、进程号或原生窗口句柄。

- [开发示例](../examples/workspaces/development.json) 把代码编辑器放在左侧，浏览器和终端分置右侧。按实际程序名替换示例中的文件名。
- [游戏示例](../examples/workspaces/gaming.json) 为启动器和语音工具留出位置。全屏游戏、最大化、最小化、挂起、置顶、系统与不可调整尺寸的窗口均不参与移动。
- **Capture positions** 把有唯一进程文件名的可用窗口保存到一个新文件。剪裁到所在屏幕的工作区。分享前检查进程名和显示器标识。多个同名窗口会略过。
- **Restore positions** 逆序还原，跳过用户后来移动过的可见窗口。**Keep positions** 保留现状并丢弃本次撤销记录。切换到其他工作空间前先选择其中一项。退出 SmoothDeck 后记录仍可用。

## 坐标和范围

文件限制为 UTF-8 JSON、64 KiB、version 为 1、1 至 32 条规则。每条规则包含 process、display、frame。process 是准确的 .exe 文件名，忽略 ASCII 大小写。display 取 primary、secondary 或枚举得到的 display- 开头的显示器键。secondary 仅在恰好两屏时指向唯一副屏，目标不明确或断开时回退主屏。临时显示器键不写进可携带的工作空间。

frame 依次是左、上、右、下边界，单位为工作区万分之一。最小跨度为 1000，换算后小于 160 × 96 物理像素的目标跳过。工作区排除任务栏预留区，副屏允许负坐标。预览与实测使用 GetWindowRect 的外框，包括系统不可见的边框。

同名窗口默认跳过。可在本机临时指定可选字段 window，取当前清单里的 window- 标识。该标识绑定窗口、进程生命周期、线程、类和程序路径，重启后可能失效。选择时同时校验 process。清单里没有窗口标题或完整路径，仍可能包含私人软件名及屏幕布局。

## 命令行

在 PowerShell 使用可等待的调用方式。仓库运行时将程序路径改成实际构建位置。离线规划只读取两个输入。

```powershell
$exe = (Resolve-Path .\smoothdeck.exe).Path
& $exe --workspace-plan .\examples\workspaces\development.json .\examples\workspaces\inventory.example.json | Out-String
& $exe --workspace-inventory | Out-String
& $exe --workspace-preview .\examples\workspaces\development.json | Out-String
& $exe --workspace-capture .\mine.workspace.json | Out-String
```

确认计划后方可执行以下命令。应用命令重新检查前台用户窗口，不要求关闭 SmoothDeck。不会激活窗口或改变层级。应用、恢复、保留操作在同一登录会话内互斥。

```powershell
& $exe --workspace-apply .\mine.workspace.json | Out-String
& $exe --workspace-restore | Out-String
```

成功的预览仍可包含跳过项，请检查 items。操作失败返回 1，参数错误返回 2。移动前逐条原子写入当前配置目录的 workspace-state.json。测量与目标不同会中止并尝试逆序回退。检查 rollback 和 pending。受保护或拒绝恢复的窗口可在恢复正常后重试。若已通过其他方式处理完毕，可显式运行 `--workspace-keep` 放弃待恢复记录。不能用别人的日志作为撤销记录。

## 验收

在可回滚的 Windows 11 x64 交互式双屏虚拟机中运行。需要 Python 3.11+ 和最小 960 × 560 的主屏工作区。测试只移动自己创建的两个窗口。按提示断开副屏，测试结束后重新连接。

```powershell
python tests/windows/workspace.py --exe $exe --synthetic-windows --unplug --output workspace.json
python tests/windows/workspace_evidence.py --exe $exe --report workspace.json
```

探针使用 GetWindowRect 独立取值，比较离线规划、在线预览、实际位置、逆序恢复、手动移动、失效标识、尺寸约束引发的部分失败与断屏。输出绑定 EXE SHA-256。用 `--simulation` 在两个脚本中复查单屏或 Wine 场景时不计入正式验收。校验器仅验证结构与一致性，原始记录来源仍需维护者核对。
