# SmoothDeck 试用模式性能基线

在可还原的 Windows 11 单屏虚拟机上安装 PowerShell 7。固定系统快照、应用目录、CPU 配额、电源计划、显示分辨率、DPI 和刷新率，关闭其他 SmoothDeck 实例。保持桌面可见，不锁屏、不操作鼠标键盘。用同一发布构建预热一次，再执行正式测量。

```powershell
pwsh -NoProfile -File scripts/benchmark.ps1 -DisposableVm -Rounds 1 -IdleSeconds 5
pwsh -NoProfile -File scripts/benchmark.ps1 -DisposableVm -OutputDirectory .\baseline-01
pwsh -NoProfile -File scripts/benchmark.ps1 -Summarize .\baseline-01\samples.json
```

输出目录必须不存在。每轮用全新的 SMOOTHDECK_HOME 运行 --try。默认五轮，每轮保存原始样本后再启动下一轮。中途失败不会算作一次完整测量。保留应用版本、文件摘要、硬件与控制条件，比较相同配置的 samples.json。测试目录中的布局、图标、应用清单和日志可能包含私人信息，不要提交到仓库。

|指标|口径|
|---|---|
|coldProfileMedianMs|进程启动至桌面窗口可见且宿主完成 WM_NULL 往返的中位数。检测间隔 10 ms，系统文件缓存可以是热的。|
|idleCpuMedianPct|就绪 5 秒后采样 60 秒，进程 CPU 时间除以墙钟时间及逻辑处理器数，取轮间中位数。|
|workingSetMaxMiB、handlesMax|每秒读取工作集和句柄数，汇总全程空闲样本最大值。另按轮记录空闲句柄净变化。|
|toggleP95Ms|向本轮进程发送切换命令到桌面置顶标志改变。默认每轮 20 次开关共 40 个样本，合并所有轮次后按升序取向上取整的第 95 百分位。含系统调度和轮询延迟，不代表合成完成、搜索耗时或帧时间。|

基线记录应同时注明电源、电池、背景类型和虚拟机环境。另用 Windows 性能工具核对 GPU 与呈现延迟。没有真实 Windows 数据前不启用回退阈值。
