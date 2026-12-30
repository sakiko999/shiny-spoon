# 发行许可和第三方组件

SmoothDeck 项目的 Cargo 许可为 [MIT](licenses/SmoothDeck-MIT.txt) 或 [Apache-2.0](licenses/Apache-2.0.txt)。发布程序和验收包时一并提供 [licenses](licenses/) 目录。它包含 [Cargo 依赖声明](licenses/Dependencies.txt)和 [Rust 1.90.0 标准库声明](licenses/Rust-1.90.0.txt)。依赖声明包含构建期工具，双许可组件选择 MIT，unicode-ident 另附 Unicode-3.0。

- [smooth-compose、smooth-motion 和 smooth-shapes](https://github.com/fursonek/smooth/tree/f8599a83c7216d11eca02cb884f4af203839281f/crates) 使用各自目录下的 MIT 许可。只使用指定提交中的这三个库。
- [pinyin 0.11.0](https://github.com/mozillazg/rust-pinyin/tree/76fc7d30de40c85f4cc7e8e138da677a172a78b4) 提供离线单字转写，仅启用 plain 特性。[pinyin-data 0.15.0](https://github.com/mozillazg/pinyin-data/blob/v0.15.0/LICENSE) 与该库采用相同 MIT 声明。输入内容不会传给网络服务。
- Windows 系统组件和系统字体由操作系统提供。请勿把系统文件打入分发包。

维护者更新 Cargo.lock 后运行 `python scripts/check_notices.py`。新增许可、拼音数据版本或 Rust 工具链须逐项复核。核对源文件后用 `--write` 重建依赖声明，审阅差异。更换工具链时，还应同步对应版本 `share/doc/rust/COPYRIGHT-library.html` 的纯文本及标准库许可。
