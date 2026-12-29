# Windows 桌面工具对照

调研基于下列上游版本的公开说明和工作流，未安装比测。链接固定到查阅时的提交。功能描述来自项目方，不作性能或稳定性背书。

|上游依据|可借鉴的做法|SmoothDeck 取舍与验收|
|---|---|---|
|[Seelen UI](https://github.com/eythaann/Seelen-UI/tree/63c14f89965861fda4fc0b813757e6740df0c0de) · [CI](https://github.com/eythaann/Seelen-UI/blob/63c14f89965861fda4fc0b813757e6740df0c0de/.github/workflows/ci.yml)|任务栏、启动器、窗口管理和 CSS/JSON 主题可组合，CI 分开检查前端和 Rust|先把字体、颜色与动效收敛为同一组参数，再开放主题。保留原生合成路线。DESIGN-001、002 要求切换后桌面和任务栏同步，导入失败可撤销。|
|[GlazeWM](https://github.com/glzr-io/glazewm/tree/5709ad0a3c7c386bbc3e38166a865ffc12937515) · [lint](https://github.com/glzr-io/glazewm/blob/5709ad0a3c7c386bbc3e38166a865ffc12937515/.github/workflows/lint-check.yaml)|工作空间有显示器绑定、存活策略和窗口规则，平台矩阵跑格式和 Clippy|把断屏回退提前到 v0.4，v0.6 才恢复窗口组合。避免以显示器枚举序号作为永久身份。|
|[Lively](https://github.com/rocksdanister/lively/tree/bbffe033a85e5b4b6f65e127bd01efef72ffa703)|全屏、电池、远程会话下可暂停壁纸|已有遮挡和锁屏暂停，增加电池与远程桌面测试。PERF-002 应验证多个暂停原因叠加时不会提前恢复。|
|[Flow Launcher](https://github.com/Flow-Launcher/Flow.Launcher/tree/603d3bfe99fae217e812324ee55d4979e8290afd) · [Windows 测试](https://github.com/Flow-Launcher/Flow.Launcher/blob/603d3bfe99fae217e812324ee55d4979e8290afd/.github/workflows/dotnet.yml)|搜索结果来源可排序，游戏时可暂停快捷键。Explorer 测试显式启动 Windows Search|先建中英文搜索样本和焦点场景，再扩展搜索来源。QA-002 记录 Explorer、交互会话、DPI 等前置条件，条件不满足时明确报告未运行。|

差异化验证任务：在同一台双屏电脑上从开发切换到游戏，再拔掉副屏并退出。检查固定应用与文件夹仍保留、窗口可见、动态背景暂停、原生任务栏回到原状态。每次候选发布保留系统版本、步骤、失败项与恢复耗时。使用合成数据，截图需脱敏。
