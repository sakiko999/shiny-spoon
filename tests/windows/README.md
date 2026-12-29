# Windows 11 桌面验收

只在全新、可回滚的交互式 Windows 11 虚拟机执行，使用普通用户、64 位 Python 3.11 以上版本和本次构建的 `smoothdeck.exe`。先关闭所有同名进程，创建虚拟机快照。不要在有私人数据或凭据的系统运行。仓库根目录下先执行单屏试用检查。

```powershell
python tests/windows/trial.py --disposable-vm target/release/smoothdeck.exe
```

## 接管和异常恢复

以下命令会实际接管测试桌面并强制终止本次启动的测试进程。参数用于明确授权测试范围，脚本无法确认虚拟机是否可回滚。

```powershell
python tests/windows/recovery.py --disposable-vm --exercise-takeover target/release/smoothdeck.exe
```

脚本依次测试试用、正常退出、运行时恢复、首分钟模拟异常退出、运行至少 65 秒后模拟异常退出，以及终止本次测试的进程树。模拟异常以退出码 101 结束进程，覆盖监护恢复路径，未执行 Rust panic hook。每次使用新的配置目录，检查其他配置的退出命令不会结束当前实例。分别在系统任务栏自动隐藏开关、图标原本隐藏或可见、多屏副任务栏可见的配置下复跑。测试期间保持显示器配置不变。

每个用例把系统构建号、各显示器 DPI、工作区四边、AppBar 状态、任务栏和桌面图标可见性、进程和日志状态写入临时目录下的 `observations.jsonl`。必须先观察到初始状态恢复、所有进程退出、恢复日志消失且无再次启动，然后再执行两次 `--restore` 验证幂等。清理动作不计为验收通过。遇到失败先保存脱敏记录，再回滚虚拟机。不要上传整个配置目录。

普通 CI 只执行 `test_*.py` 中的判定逻辑和只读系统接口检查。它们不启动桌面，也不能代替这组验收。

## Explorer 重启和会话切换

```powershell
python tests/windows/session.py --disposable-vm --exercise-takeover target/release/smoothdeck.exe
```

按终端提示，在测试机任务管理器里重启 Windows 资源管理器，再锁屏、解锁。脚本只观察资源管理器 PID 和会话锁定标志。两次转换都应找回原进程的桌面、任务栏和托盘图标，恢复日志应与接管前一致。需要在系统托盘中允许显示 SmoothDeck 图标。若系统无法返回图标位置或会话状态，保留失败记录并检查虚拟机设置。

## 无托盘退出

```powershell
python tests/windows/shortcut.py --disposable-vm --exercise-takeover target/release/smoothdeck.exe
```

先确认测试机上 `Ctrl + Alt + Shift + Q` 未被占用。第一个用例按提示用此组合键退出，不点击托盘。第二个用例由测试进程占用同一组合键，等待终端确认已检查冲突提示后再关闭对话框。脚本核对提示包含两个备用命令，弹出时尚未接管桌面，且退出后能重新注册按键。

## 混合 DPI 显示器热拔插

```powershell
python tests/windows/display.py --disposable-vm target/release/smoothdeck.exe
```

此项使用试用模式。在虚拟机内启用两个缩放比例不同的显示器，关闭全屏应用。按终端提示断开主屏，再恢复原布局和缩放。脚本核对当前主屏的物理边界、桌面和任务栏窗口 DPI、原生任务栏上方的渲染区域与非空点击区域。试用期间不能产生恢复日志。退出时核对原始 Explorer 状态。
