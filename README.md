# SmoothDeck　1.0.0-rc.1　·　验收文件

**供 Windows 11 x64 隔离验收。当前候选程序未正式签名。** 请在可恢复快照、无个人资料的虚拟机中使用普通账户。直接双击 EXE 会接管桌面和任务栏。请从验收包中的只读检查与 `--try` 试用开始。

这是候选版的测试材料分支。代码和任务清单位于[候选源码分支](https://github.com/sakiko999/shiny-spoon/tree/candidate/v1.0)。

[验收 ZIP](./SmoothDeck-1.0.0-rc.1-windows-x64-review.zip) · [手册 PDF](./SmoothDeck-1.0.0-rc.1-acceptance.pdf) · [分工 XLSX](./SmoothDeck-1.0.0-rc.1-review.xlsx) · [校验清单](./SmoothDeck-1.0.0-rc.1-SHA256SUMS.txt) · [构建记录](./BUILD.json)

## 这一版可以试什么

- 用 Ctrl+Z 和 Ctrl+Y 撤销及重做布局调整，用拼音首字母搜索，拖入多个快捷方式，按 F3 浏览页面缩略图。
- 在「工作空间」预览已打开的窗口，确认后调整位置，检查手动调整、部分失败回滚和断屏后的行为。
- 从托盘导入本地 JSON 卡片和主题，按 F6 使用卡片。随包提供示例、高对比度和减少动画检查步骤。

## 验收入口

1. 下载 `SmoothDeck-1.0.0-rc.1-windows-x64-review.zip`，从可信渠道核对摘要。另附包含三个文件摘要的 SHA256SUMS 清单。
2. 按[虚拟机指南](https://github.com/sakiko999/shiny-spoon/blob/312efabb9f22e7c1c03fe17319a3eb9b91e8adbb/docs/VM_REVIEW.md)检查压缩包及解压目录。请保留 `.agent` 等子目录。验收端需 Python 3.11 以上和 PowerShell 7.2 以上，无需 Rust。
3. 从 `SmoothDeck-review/REVIEW.html` 打开离线总览和手册。配套 PDF 含可打印的空白核对表，XLSX 用于分配 8 组测量、12 项人工观察和跟踪 169 项任务。工作簿只供协调。
4. 通过 `scripts/acceptance.py` 按批次收集并复核原始证据。不要向公开仓库上传用户配置、原始日志或私人截图。

## 构建与校验

[源码提交 312efabb9f22](https://github.com/sakiko999/shiny-spoon/commit/312efabb9f22e7c1c03fe17319a3eb9b91e8adbb) · [双平台检查 #52670718422](https://github.com/sakiko999/shiny-spoon/actions/runs/52670718422) · [变更与迁移](https://github.com/sakiko999/shiny-spoon/blob/312efabb9f22e7c1c03fe17319a3eb9b91e8adbb/CHANGELOG.md) · [正式发布条件](https://github.com/sakiko999/shiny-spoon/blob/312efabb9f22e7c1c03fe17319a3eb9b91e8adbb/docs/RELEASE.md)

Windows MSVC 构建通过 272 项 Rust 测试、102 项 Python 测试、临时配置命令行检查及合成安装事务测试。压缩包来自同一份 Windows 构建，附带 BUILD.json、校验清单和第三方许可。

| 文件 | SHA-256 |
|---|---|
| 验收 ZIP | `8685935f8ce83206301b51e8d4cc259aed92ea7efe8a07140cd1a3a0d0b54ba0` |
| 内含 EXE | `6a072f00da8079ba725c67fa759d52a308f90fba7679232a90ae9a05a1b1dff4` |

## 尚待完成

真实 Windows 11 交互验收、正式签名、签名升级与回滚、卸载恢复、连续 24 小时观测和维护者审批另行安排。正式安装工具拒绝未签名程序。重新编译或签名后必须使用新批次重新采集。
