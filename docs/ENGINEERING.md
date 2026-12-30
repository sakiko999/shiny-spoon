# 工程与测试约定

## 边界

- deck-core 负责 Board、编辑、布局、搜索、任务栏模型及持久化，可在 Linux 无窗口测试。状态转换先写纯函数测试，平台细节留在 deck-win。
- deck-win 的 main 管生命周期，app 编排事件，scene 与 taskbar_ui 负责呈现，text 管 DirectWrite，background 管后台渲染。先在 crate 内分模块，再根据依赖决定独立 crate。
- shell_native 与 guard 共同承担接管与恢复。隐藏原生界面前必须有有效日志。恢复要幂等，未完整恢复时保留日志。不得通过跳过恢复来减少启动耗时。
- 设计约束：以逻辑像素定义间距，文字跟随系统缩放。焦点、悬停和按下应可区分，降低动画时仍有状态反馈。检查亮暗主题、100%/150%/225% 文字与混合 DPI。

## 验证

从仓库根目录运行 `python scripts/verify.py`（Linux 可用 python3）。Python 3.11+、rustup、固定工具链见 rust-toolchain.toml。Linux 需 gcc-mingw-w64-x86-64 和 `rustup target add x86_64-pc-windows-gnu`，Windows 需 Visual Studio C++ Build Tools 与 Windows SDK。首次执行 `cargo fetch --locked`，离线可设置 CARGO_NET_OFFLINE=true。

入口检查排期和调度测试、桌面验收脚本的只读判定测试、rustfmt、核心测试、全目标 Clippy 和 release 构建。Windows 还运行 deck-win 单元测试、--version 和隔离的命令行冒烟测试。普通 CI 禁止接管桌面。Windows GNU 交叉编译不能证明 MSVC 或图形行为。涉及发布、存储和恢复的变更要求双平台通过并注明未覆盖的失效场景。

构建后通过 `scripts/check_release.py` 读取 EXE 的资源表。Windows 用只读资源映射，Linux 用 MinGW binutils 的 `x86_64-w64-mingw32-windres` 提取。两者都校验嵌入清单中的 PerMonitorV2、长路径支持、asInvoker 与 uiAccess，以及文件名、产品名和工作区版本。即使编译脚本仅警告资源编译失败，缺失资源的产物也无法通过检查。可在仓库根目录对已有文件单独运行检查。

```powershell
python scripts/check_release.py target/release/smoothdeck.exe
```

## Windows 11 验收

[验收手册](../tests/windows/README.md)提供独立试用、接管、异常终止、重复恢复和证据收集步骤。

仅使用可回滚、无私人数据和令牌的交互式虚拟机。记录系统构建、Explorer 会话、显示器、DPI、图标可见性、任务栏自动隐藏与工作区矩形。设置 SMOOTHDECK_HOME 到本次测试独立目录。先 --try、--quit 核对无接管，再测试正式启动、异常退出和 Explorer 重启。检查日志生命周期、任务栏、工作区与桌面图标。重复 --restore 后应幂等。失败先保存脱敏证据，再回滚快照。缺少 Explorer 或交互会话时标记未执行。

## 性能基线

固定硬件、电源、分辨率、刷新率、应用数量与背景，预热后采集五轮。区分冷启动到可交互、空闲 60 秒 CPU/GPU、搜索及拖拽 P95、工作集、句柄、24 小时增长趋势。初步目标为冷启动小于 1 秒、静态平均 CPU 低于 0.5%、搜索 P95 低于 30 ms。先记录实测方差再设置阻断阈值。

先在干净的单屏 Windows 11 交互式虚拟机创建快照。确认没有其他 SmoothDeck 实例，以普通用户运行以下试用测试。

```powershell
python tests/windows/trial.py --disposable-vm target/release/smoothdeck.exe
```

脚本使用全新临时目录，检查宿主进程、布局生成、原生任务栏及图标可见性、主工作区和退出结果。终端输出包含证据目录。此测试通过工作区变化检测意外的 AppBar 占位，不覆盖多屏、完整接管或强制终止场景。

## 配置诊断与测试

用 PowerShell 执行 `$report = .\smoothdeck.exe --diagnose | ConvertFrom-Json`。先校验 `$LASTEXITCODE`、`$report.schema`（当前为 1）和 `$report.instance_running`。退出码 0 表示离线配置可正常加载或首次启动，1 表示需要检查，2 表示参数无效。只读检查没有占用配置锁，在线结果仅供参考。报告仅输出状态、版本和计数，不包含原始路径、文件内容、异常或应用名。

Windows 运行 `python scripts/check_cli.py target/release/smoothdeck.exe` 可单独核验。测试使用临时目录和虚构数据，逐次比对诊断前后的文件字节和最后修改时间，再用 --recover-layout 验证备份序号、损坏归档及未来版本保护。找不到布局和历史、主文件仍有效或版本过新时，整个目录树应保持不变。恢复成功时仅允许写入主布局和必需的损坏归档。全程不启动桌面，不执行 --restore，不向正在运行的实例发送窗口消息。

显式恢复选好备份后，会先归档原有损坏布局，再写入并刷出同目录临时文件。替换前再次逐字节核对选中的备份和主布局。两者有变动或读取失败时停止恢复，保留已完成的归档。此时应先暂停同步软件，备份整个配置目录，再核对当前布局和备份后重试。独立写入者仍可能在最后一次核对与重命名之间修改文件。

同一命令还会暂时持有一个独立测试配置的实例锁，使用绝对路径、相对路径、含父目录的路径及正斜线形式分别运行诊断和布局恢复。诊断应报告占用，恢复应拒绝并保留所有文件。另一个配置应可独立恢复，释放锁后第一个配置也可恢复。测试不会持有默认实例锁或 Explorer 接管锁。

## 准备离线验收包

在仓库根目录完成统一验证后，用同一次构建的 EXE 生成新 ZIP。Windows 原生构建传入 `target/release/smoothdeck.exe`，Linux 交叉编译示例如下。

```bash
python3 scripts/prepare_review.py target/x86_64-pc-windows-gnu/release/smoothdeck.exe target/SmoothDeck-review.zip
```

命令先只读校验程序资源，再将该快照与指定的测试脚本、手册、任务清单和文件摘要打包。已有目标文件会被拒绝。脚本不会启动候选程序、采集桌面信息或上传文件。另行传递命令输出的 ZIP 摘要。解压后从包内 README 开始，内容见[验收包使用说明](VM_REVIEW.md)。包内清单仅供查看，验收结论回到开发仓库审核。

## 复核同一源码的 Windows GNU 构建

默认统一验证使用普通构建，链接时间及源码绝对路径可能进入 EXE。同一提交的两个普通构建可以有不同摘要。要在不同检出路径核对相同程序，先固定 Linux 环境、Rust 工具链、Cargo.lock 和 MinGW 版本。以下入口仅用于交叉编译候选，不修改默认 CI、开发构建或当前终端的编译选项。

```bash
python3 scripts/build_candidate.py
python3 scripts/prepare_review.py target/gnu-review/x86_64-pc-windows-gnu/release/smoothdeck.exe target/review.zip
```

在另一个干净检出中，用第一条命令输出的 **EXE** 摘要重新构建。不要填 ZIP 或 Git 提交的摘要。可通过 `--target-dir` 指定独立编译目录。

```bash
python3 scripts/build_candidate.py --expect-sha256 "$EXPECTED_EXE_SHA256"
```

脚本只在 Cargo 子进程内设置编译选项。它替换已有的 `RUSTFLAGS` 与 `CARGO_ENCODED_RUSTFLAGS`，将仓库和 Cargo 缓存路径映射到 `/src`、`/cargo`，并要求 GNU 链接器将 PE 时间戳置零。默认输出为 `target/gnu-review`。资源校验失败、PE 头时间戳非零或预期摘要不匹配时命令失败，不启动程序。锁定的依赖已缓存时可加 `CARGO_NET_OFFLINE=true`。

这项对照仅覆盖相同编译环境的不同检出路径。变更系统工具链、依赖来源、Cargo 配置或构建目标后，必须重新比对。不同程序摘要的桌面记录不能混用。文件摘要用于识别构建，签名与可信来源仍须单独确认。

## 发行边界

候选分支中的 Build SmoothDeck 对主分支、PR、版本标签及手动运行保持双平台验证。构建令牌只读，Windows 工件包含 MSVC EXE 和同轮 SHA-256。任何标签都不能在此工作流中创建 GitHub Release 或覆盖已发布的附件。构建工件未签名，属于测试输入。仓库其他分支仍可能使用旧流程，在这项改动合并之前不要从旧提交推送发布标签。

仅在维护者验证来源、正式签名、同一摘要的 Windows 11 验收、审核结论及版本号之后，由维护者在受信工作站处理发布。发布时使用经过验收的同一份已签名文件和许可，不能改用标签事件新编译的程序。签名私钥和服务凭据不进入代码、日志或验收包。

## 核对 Windows 构建来源

从已检出的对应提交运行 `python scripts/build_provenance.py <GitHub运行编号> <仓库外的新目录>`。需要可读本仓库 Actions 工件的 gh CLI。脚本只向 GitHub 读取数据，不执行下载的 EXE。检查同仓库、同一提交和运行尝试，两个 verify 作业以及各自必要步骤均通过，随后核对外层 ZIP 的 GitHub SHA-256、文件集合和内层程序校验值。

保存原始 `github-artifact.zip`、`BUILD.json`、程序与摘要。来源记录用于离线关联版本、提交、任务、ZIP 与 EXE，不能替代受信渠道的独立核验。工件有过期时间。重新构建相同源码也可能生成不同摘要，请始终保留实际测试过的文件。
