# Windows x64 便携包

[发布说明](release.md) · [交叉构建脚本](../packaging/cross-windows.py) · [全窗口测试](ui-testing.md) · [SVN 真实仓库测试](../crates/svn/tests/real_svn.rs)

## 启动和核验

从 `dist/windows` 取出 `VSCTree-0.1.9-Windows-x64.zip` 和同名的 `.sha256` 文件。在 Windows x64 的 PowerShell 中进入下载目录，核对散列，解压到一个新目录。

```powershell
$zip = "VSCTree-0.1.9-Windows-x64.zip"
$expected = ((Get-Content "$zip.sha256" -Raw) -split '\s+')[0]
if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $expected) { throw "ZIP hash mismatch" }
Expand-Archive $zip -DestinationPath .\Check
Set-Location .\Check\VSCTree
.\vsctree.exe --probe 2>&1 | Out-String
```

输出应含 `SVN 1.15.0` 和解压目录内的 `svn\bin\svn.exe`。主程序使用 Windows GUI 子系统，通过管道可以读取诊断文本。双击 `vsctree.exe` 启动窗口，或传入已有工作副本的绝对路径。可用下列命令单独核对工作副本状态。

```powershell
.\vsctree.exe --status "C:\work\sample" 2>&1 | Out-String
```

保留完整目录结构，包括 `vsctree-bundle`、`svn\bin`、`svn\ssl\cert.pem` 和 `Licenses`。无需系统 SVN。Windows 预览版主程序未做 Authenticode 签名。散列可以核对文件完整性，发布者身份需要另行核实。

## 0.1.9 文件状态和选择

在 Wine 11.0 中文环境中，主程序 42 项、SVN 引擎单元 5 项、真实本地 SVN 35 项、视图 11 项，共 93 项通过。新增用例核对中英文状态标记、状态名称和复选框名称，确认预览没有引入勾选。解压最终 ZIP，使用包内 SVN 验证探测、双副本、提交与历史，再用 svnlook 和状态查询交叉检查。见[27 份 AMD64 导入表](../dist/windows/VSCTree-0.1.9-Windows-x64.zip.imports.txt)和[测试清单](verification-0.1.9.txt)。本轮没有原生 Windows 桌面或系统凭据授权结果。

## 0.1.8 多目录浏览与高缩放

Wine 11.0 中文环境完成 92 项测试。新增四项覆盖树行布局、隐藏勾选、键盘、切换副本与嵌套检出边界。最终 ZIP 使用同一份已测试的程序并同步随包说明，在独立环境解压、检查包内助手、双副本、选择提交、混合版本、日志和更新。[27 份 AMD64 导入表](../dist/windows/0.1.8/VSCTree-0.1.8-Windows-x64.zip.imports.txt)及[实测记录](verification-0.1.8.txt)可供核对。英文 CP1252 的历史复测属于 0.1.7。原生 Windows 的图形与凭据授权仍待验证。

## 0.1.7 检出与工作副本切换

在 Wine 11.0 中文环境中通过 88 项测试。新增中英双语 200% 焦点检查和两个同名工作副本的交互检查。首次运行时测试在预期路径中混用了正斜线和反斜线。改为按平台逐段拼接，重新验证完整工作区。英文 CP1252 另测其中 11 项，覆盖 C#、批量提交、选择性提交、检出、缩放及同名副本切换。详见[测试清单](verification-0.1.7.txt)。

## 0.1.6 构建和回归

在 Apple Silicon 上隔离安装 Rust 1.101.0 的 GNU x64 目标和 LLVM 工具，使用带校验和的 Zig 0.14.1 与 Wine 11.0。全新构建时，C 编译命令误带链接阶段的导入库，Zig 报 `coff does not support linking multiple objects into one`。分离编译和链接入口，编译时去除 Rust 传入的目标三元组，显式传 Zig 支持的目标。重新构建并验证 27 个 PE 文件，包括新纳入的 svnversion.exe。

在中文代码页中，长路径回归因测试辅助函数将 `svn add` 的进度文本强行按 UTF-8 解码而失败。现用 `--quiet` 准备文件，程序仍从 SVN XML 读取路径。测试确认两个长同前缀文件可以单独选择和复核。若 CLI 明确返回 `E721113`，该布局测试改用同等长度的英文后缀。其他错误仍标为失败。另在英语 CP1252 的独立 Wine 前缀复核长路径和 C# 两种差异视图。详情见[实测矩阵](verification.md)。

0.1.6 使用 Wine 11.0 在中文环境通过 86 项测试。英语 CP1252 的额外 7 项包含长同前缀路径、C# 左右与统一差异、四项 C# 仓库测试和批量提交清单。详见[测试清单](verification-0.1.6.txt)和[依赖检查](../dist/windows/0.1.6/VSCTree-0.1.6-Windows-x64.zip.imports.txt)。

## 代码页与路径限制

Windows 版 SVN 1.15.0 把命令行参数转换到活动 ANSI 代码页，也按该代码页读取 `--targets`。提交说明通过 `--encoding UTF-8 -F` 单独传入。英文 CP1252 环境下，部分中文路径会触发 SVN 的 `E721113`。遇到这类错误，请在能无损表示这些路径的环境中处理。更改终端显示编码无法保证改变进程的 ANSI 代码页。

VSCTree 在 Windows 上将长提交清单逐项编码并解码比对。不能精确还原时，提交会在调用 SVN 前停止。检出到含空格和 `@` 的目录时，程序先验证空目录，再以该目录为当前目录执行检出。移动目标中的末尾空格、末尾句点或最后一个 `@` 前紧邻的空格、句点可能被 SVN 去掉，应用会拒绝这些目标。

## 在 macOS 上复现

本轮使用 Apple Silicon、Rust 1.101.0、Zig 0.14.1、Python 3、curl、Bash 和 Xcode 命令行工具。原生 Windows MSVC 构建见[发布说明](release.md)。交叉构建使用 `x86_64-pc-windows-gnu`，下载的工具可以放在独立的临时目录中。进入源码根目录，在已有 rustup 的终端运行下列命令。

```sh
tools="$(mktemp -d)"
export CARGO_HOME="$tools/cargo" RUSTUP_HOME="$tools/rustup"
export RUSTUP_TOOLCHAIN=1.101.0
rustup toolchain install 1.101.0 --profile minimal --component llvm-tools-preview \
  --target x86_64-pc-windows-gnu
cargo fetch --locked --target x86_64-pc-windows-gnu
python3 -m pip install --no-deps --target "$tools" \
  'https://files.pythonhosted.org/packages/16/a8/6989b2d0f61f6b33ec7f711b48089fc9d1a53787ce657e81b0b941d22f59/ziglang-0.14.1-py3-none-macosx_12_0_arm64.whl#sha256=eae7d46746b8e80a4d1a8369b09f7a6aace973ee39207b1b63cfb6bb086e84dc'
python3 -B packaging/cross-windows.py --zig "$tools/ziglang/zig" \
  --output "$tools/windows"
```

脚本从 [sources.lock](../packaging/sources.lock) 读取 VisualSVN 提供的 Apache 命令行包、CA 集合和许可的下载地址及 SHA-256。首次运行需要网络，已验证文件可通过 `--downloads` 重用。Cargo 编译使用 `--locked --offline`。默认编译目录为 `target/windows-cross`，省略 `--output` 时输出到 `dist/windows`，不会覆盖同名文件。除 ZIP 和散列清单外还会保留完整目录和 `.zip.imports.txt` 报告。ZIP 含文件时间，重新构建时散列可能不同。

## Wine 无头验收

本轮用 [Wine Stable 11.0_1 x64](https://github.com/Gcenx/macOS_Wine_builds/releases/download/11.0_1/wine-stable-11.0_1-macos-x64.tar.xz)，归档 SHA-256 为 `b50dc50ec7f41d58b115a6b685d4d1315ba3c797bd3aa0f49213f2703cb82388`。Apple Silicon 主机需能运行该 x64 版本。将已校验的归档展开到上面的工具目录，再运行以下命令。

```sh
wine="$tools/Wine Stable.app/Contents/Resources/wine/bin/wine"
python3 -B packaging/cross-windows.py --zig "$tools/ziglang/zig" \
  --wine "$wine" --wine-tests --output "$tools/windows-tested"
cd "$tools/windows-tested"
shasum -a 256 -c *.zip.sha256
unzip -tq *.zip
```

`--wine` 在临时 HOME 与独立的中文 Wine 前缀中把 ZIP 解压到带空格的路径。脚本使用独立工具建立本地仓库，实际从解压目录运行应用和 SVN。加上 `--wine-tests` 会编译并运行 Windows 工作区测试，测试工具和测试二进制均留在归档外。

| 0.1.0 基线实测项目 | 结果 |
| --- | --- |
| 归档与依赖 | ZIP 校验通过。LLVM 检查了应用、SVN 和 24 个 DLL 的 AMD64 架构及静态导入表，未发现缺失的第三方直接依赖 |
| 包内程序 | `--probe` 指向包内 SVN。两个工作副本完成含中文、空格和 `@` 文件的选择性提交与更新。用日志、svnlook 和 `--status` 核实未选项仍留在第一份工作副本 |
| 主程序 | 17 项通过，覆盖平台配置、工作线程、紧凑布局、拖放、筛选、提交、还原、冲突、键盘、缩放和 5000 项列表 |
| SVN 与视图 | 20 项真实 SVN 集成、2 项引擎单元和 10 项视图测试通过。默认跳过两个[大型基准](performance.md)和需要独立 Apache DAV 的 [HTTPS 测试](https.md) |
| 另测代码页 | CP936 和 CP1252 各通过 20 项集成测试。仓库中同时修改 150 个中文文件及 150 个可能误解码出的同名候选文件。CP936 下仓库日志逐项吻合所选 150 项。CP1252 下提交前拒绝，仓库仍在原版本，300 个修改全部保留 |

Wine 测试使用 egui 无头窗口和真实 Windows 程序。原生 Windows 安装、图形驱动、中文字体与输入法、凭据管理器、系统文件选择器、真实 HTTPS 证书链和 SmartScreen 行为仍需在 Windows 实机验收。公开分发前还需确认 VC++ 运行库的再分发授权及签名流程。
