# 本地卡片与主题

SmoothDeck 接受 UTF-8 JSON，可带 BOM。先把下载的示例复制到本地目录，核对文字与图标。文件只声明数据，不能注册热键、运行命令、嵌入网页、读系统环境变量或触发定时操作。不会根据清单中的 URL 下载资源。文件选择器能访问的网络目录仍由 Windows 决定。

## 从托盘试用

1. 在托盘中选择 Cards → Install cards，打开 [today.cards.json](../examples/extensions/today.cards.json)。请将 [check.icon.json](../examples/extensions/check.icon.json) 放在同一目录。确认后将替换当前包，先用 Export cards 导出需要保留的内容。
2. 在空闲桌面按 F6 或选择 Show cards。左右键和 PgUp/PgDn 换卡，Home/End 到两端。清单内用上下键或滚轮选条目，回车、空格或点击切换勾选。按 F1 或点击信息按钮可读完整长文。按 Esc 或 F6 返回。
3. 在跳页或搜索卡上按回车或单击操作区。不存在的页会显示提示。搜索只填入本机搜索框，需要用户再次操作才能打开应用。
4. Export cards 写到新文件，图标随包导出。Remove cards 经确认后清除当前卡片与个人勾选记录，源文件和已导出的文件仍在。
5. 选择 Themes → Import theme 导入 [harbor.theme.json](../examples/extensions/harbor.theme.json)。用 Restore previous theme 在前后两份间切换，Use defaults 恢复默认外观。主题不改变应用排列。

## 命令行

先退出当前配置的 SmoothDeck。以下示例在解压目录的 Windows 命令提示符中运行。安装命令直接替换当前包，移除命令会直接删除勾选记录。建议首次使用独立的 SMOOTHDECK_HOME。

```bat
set "SMOOTHDECK_HOME=%TEMP%\smoothdeck-cards-%RANDOM%"
smoothdeck.exe --cards-install examples\extensions\today.cards.json
smoothdeck.exe --cards-list
smoothdeck.exe --cards-export "%SMOOTHDECK_HOME%\portable.cards.json"
smoothdeck.exe --theme-import examples\extensions\harbor.theme.json
smoothdeck.exe --theme-export "%SMOOTHDECK_HOME%\portable.theme.json"
smoothdeck.exe --theme-restore
smoothdeck.exe --theme-reset
smoothdeck.exe --cards-remove
```

`--cards-list` 输出 installed、cards 和 tasks 三个字段。`cards-state.json` 保存包和勾选记录。重装时只继承 ID 与条目原文都完全相同的勾选。`theme-state.json` 保存当前主题和上一份主题。两者均独立于 `board.json`。文件损坏或运行中被外部改写时，退出程序、先备份再检查或移走出错的文件。不要把个人状态文件作为模板分享。导出的包去掉了勾选记录，仍然包含清单、便签和搜索词。

## 版本 1 的边界

包需要 `version: 1`、1–40 字符的 `name` 和 1–12 项 `cards`。每张卡需要 `id`、`title` 和 `content`。ID 由 1–40 个英文字母、数字、下划线和连字符组成，包内忽略大小写判重。标题上限 40 个字符。文本都必须有非空白内容，禁止控制字符和双向覆盖符。长度按 Unicode 标量值计算。未知版本、额外字段和非法内容会使整个文件失效。

| content.kind | 其余字段 | 行为 |
|---|---|---|
| note | text，最多 180 字符 | 展示静态文本 |
| checklist | items，1–8 条，每条最多 48 字符 | 去掉两端空白后不得重复 |
| progress | label，最多 48 字符，value 为 0–100 的整数 | 展示静态进度 |
| page | number 为 1–2048 的整数 | 从 1 开始计页 |
| search | query，最多 64 字符 | 本机应用搜索 |

可选 `icon` 支持 `{"file":"check.icon.json"}` 或 `{"rows":["....","...#","#.#.",".#.."]}`。外部图标文件必须是同目录的 `名称.icon.json`，名称字符与 ID 相同，禁用设备名。文件内容就是 rows 对象。4–32 像素正方形用点和井号表示透明与强调色，至少有一个着色点。禁止目录、URL、末端符号链接和重解析文件。每次读取图标最多 4 KiB，同一包装入时累计 16 KiB，重复引用重复计入。清单及展开后格式化的导出文件各限 64 KiB。

主题文件上限 16 KiB，`version` 为 1。`accent` 为 `null`、省略或 `"#RRGGBB"`。`text_percent` 为 100–225，`spacing_percent` 为 80–125。`motion` 支持 `system` 和 `reduced`。Windows 的更大字号、减少动画和对比度主题优先。
