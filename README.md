# JSON Arbor

面向大文件的 JSON / JSONL 树编辑器。节点放在连续内存的 arena 里，界面只绘制当前视口里的行，所以展开一个几十万元素的数组也不会把整棵树画出来。

## 运行

```bash
cd json-arbor
cargo run --release
cargo run --release -- path/to/file.json
cargo run --release -- --demo 200000
```

调试构建能用，但解析和生成演示数据会慢一截。看大文件时用 `--release`。

把文件拖进窗口也可以打开。多行、每行一个 JSON 值的文件会按 JSONL 载入成数组。

## Windows 安装包

在 GitHub 的 [Actions](https://github.com/royal-zhou/json-arbor/actions/workflows/windows-installer.yml) 打开成功的 **Windows installer** 构建，下载 **JSON-Arbor-Windows-x64**，解压后运行其中的 `-setup.exe`。安装包适用于 Windows 10 / 11 x64，按当前用户安装并创建开始菜单快捷方式。

在配有 Rust stable、Visual Studio C++ 构建工具、Windows SDK 和 NSIS 的 Windows x64 环境中，也可在 PowerShell 运行 `./scripts/package_windows.ps1`，安装包会生成在 `target/dist/`。

## 能做什么

- 打开、保存、另存为。未修改且小于 32 MB 时，保存仍写原始字节。
- 树形折叠。根默认展开，其余容器默认折叠。
- 虚拟滚动。滚动条用 `f64` 映射行号，不依赖 egui 的 `f32` 内容高度，避免百万行时滚动抖动。
- 搜索键和值，结果边扫边出，跳转时自动展开祖先。
- 路径跳转：`$.a[0].b` 或 JSON Pointer `/a/0/b`。
- 改键、改值、改类型、增删、复制节点、替换子树、导出子树。
- 源码视图可用「格式化」和「压缩」切换 2 空格缩进与单行 JSON。
- 节点菜单中的「序列化为字符串」可把节点变成 JSON 字符串。已有字符串可用「编辑字符串中的 JSON」展开内容，改完点「写回字符串」，将修改压缩并写回原字段。也可复制带引号和转义的结果。
- 撤销 / 重做。数字按字面量保存，不经过 `f64`，大整数不会丢精度。

## 快捷键

| 按键 | 作用 |
| --- | --- |
| ⌘/Ctrl+O | 打开 |
| ⌘/Ctrl+S | 保存 |
| ⌘/Ctrl+Shift+S | 另存为 |
| ⌘/Ctrl+Z / Shift+Z | 撤销 / 重做 |
| ⌘/Ctrl+F | 搜索 |
| F3 / Shift+F3 | 下一个 / 上一个匹配 |
| ⌘/Ctrl+C | 复制选中 JSON |
| ⌘/Ctrl+Shift+C | 复制路径 |
| 方向键 | 移动；左右键折叠或展开 |
| Delete | 删除节点 |

## 为什么快

解析器直接把 token 写进节点池，不先建成 `serde_json::Value` 再拷贝一遍。重复的键会驻留成一份字符串。

每个节点缓存自己展开后占多少行。子节点高度一致时（最常见：展开的大数组，元素都是折叠对象），定位任意行是一次除法。高度不一致的宽节点才建前缀和，二分查找。视口只从首行向后走大约一屏。

搜索在 UI 线程分片进行，每帧扫几万个节点，窗口不会被一次全量扫描卡住。解析在独立线程里跑，并报告已读字节。

## 限制

- 编辑后的保存会重新序列化，不保留原来的缩进和键顺序以外的空白。勾选「保存时缩进」才会输出 2 空格格式。
- 超过约 20 万字符的字符串不放进输入框，避免把文本控件拖死。可以导出或整段替换。
- 复制到剪贴板的子树限制在约 20 万节点 / 32 MB。更大的用「导出子树」。
- 撤销栈最多 200 步。删除的节点仍留在 arena 里，直到关闭文件。
