# VSCTree 开发预览版

本版供开发验证。应用使用内置 Apache Subversion 1.15.0，支持本地 file:// 和 HTTPS 工作副本。建议先用临时仓库演练选择性提交和冲突处理。还原会丢弃本地修改，应用不会另存备份。打开本地仓库前请确认来源可信，写入可能触发仓库现有钩子。

## macOS 0.2.0

- 支持打开、初始化和克隆 Git 工作树。Git 功能需要本机安装 Git，使用系统和仓库的 Git 配置。内置 SVN 继续独立可用。
- 提交只写入本地选定路径，推送另行确认。部分暂存文件需先核对两份差异。拉取只允许快进。支持本地与 HTTPS，SSH 地址仅能使用本地工作树操作。
- 安装后可将 Git 子目录拖入窗口，核对分支、短哈希和改动列表。详见源码树 docs/git.md。现有 Windows 与 Linux 便携包仍为 0.1.9，只包含 SVN 工作流。

## 0.1.9

- 在本地改动和文件树中同时显示状态标记和中文或英文名称。M 表示修改，A 表示新增，D 表示删除，C 表示冲突，? 表示未纳管，✓ 表示正常。移入和移出使用不同方向的箭头。
- 列表右侧的状态标记只说明文件状态。选择提交使用左侧复选框。即使折叠目录或过滤列表也请检查隐藏的已选数量。
- 中断更新有时会在磁盘留下尚未登记的文件，再次更新时 SVN 可能报告树冲突。先核对文件内容与仓库状态。无法安全判定时保留冲突，在外部 SVN 工具处理后刷新。

## 0.1.8

- 文件树可以同时展开多个目录。按 →展开目录或移到首个可见子项，按 ←收起或返回上层。双击目录仍可单独进入，再用“上一级”返回。
- 收起后保留子目录的展开位置，再次展开时读取当前内容。切换副本时分别记住各自的展开位置。刷新时若目录变成嵌套工作副本，应用会跳过该目录并清除过期记录。
- 折叠目录或过滤列表会显示隐藏的已选数量。提交前请核对清单，预览文件不会自动勾选。最小窗口在 200% 缩放时，筛选框与标题并排，文件树第一行可完整操作。
- C# 预览继续支持 UTF-8、UTF-16 与 GBK。遇到 SVN 误设的二进制属性，可解码源码仍能查看差异，应用不会改写文件编码或 SVN 属性。

## 0.1.7

- 同名工作副本会在侧边栏、最近列表和工作台标题里补上能区分它们的父目录。切换副本时仍按完整路径保存勾选和草稿。
- 复核提交、还原和计划删除时，“其他改动”计入未纳管等未受此次操作影响的列表项，数字与工作台一致。未纳管文件仍需先手动加入版本控制。
- 高倍缩放时，弹窗会随键盘和辅助功能焦点滚动，检出按钮和输入框可以重新进入视野。使用大小写混合的本地仓库协议名也会显示钩子风险提示。

## 0.1.6

- 修复 HTTPS 仓库地址末尾有 `/` 时无法读取同一地址已存密码的问题。使用 `HTTPS://` 也会显示账号表单。凭据仍按账号、仓库路径和端口区分。首次检出默认仅供当前会话使用。
- 三个平台都包含 C# 源码预览和混合版本显示的更新，随包提供 svn 与 svnversion 1.15.0。启动前请退出旧版本，使用新包的完整目录。
- macOS 是首发平台。Windows 和 Linux 是跨平台验证包。各平台的原生凭据授权、操作系统支持和签名状态请查阅源码树 docs/verification.md。

## macOS 0.1.5

- 状态栏现在区分工作副本版本、混合版本、切换路径与稀疏检出。更新后同时显示版本和未解决冲突。预览标题继续使用单个文件的 BASE。
- 随包附带 svnversion 1.15.0。版本查询在本地完成，未完成或锁定的副本显示版本未知。命令行 `--status` 增加版本行，最后一行保留原有改动和冲突计数。
- [实测与截图](revisions.md)覆盖真实选择性提交和更新。macOS 包使用本机临时签名，未公证。Windows 和 Linux 已有包保持 0.1.0。

## macOS 0.1.4

- 选择提交窗口独占输入，辅助功能可以区分预览和真实勾选，禁用的提交及复核控件说明原因。
- 更换 HTTPS 账号会清除旧密码和保存授权。系统存储拒绝时，可取消或仅在当前会话使用凭据。
- “设置”中可选择 KDiff3.app。与编辑器草稿不同的结果需确认导入。退出工具不会自动解决冲突，确认保存后仍需单独提交。KDiff3 单独安装，默认可用内置三方编辑器。
- 详见[实机测试与限制](desktop-0.1.4.md)及[本地归档校验](verification.md)。此包为 arm64 本机临时签名版本，未公证。

## macOS 0.1.3

修复筛选后空格误选、刷新中无法滚动、空文件方向和过长路径显示。历史二进制对照会查询可用的修订大小。断线、传输截断及写入时空间不足会进入待核对状态。恢复时先检查已写入的内容和历史，释放空间并确认没有其他客户端操作。若仍有 SVN 管理锁，需独立处理。再刷新、核对并按需更新补齐。详见[恢复演练](desktop-lab.md)。

本机使用 ad hoc 签名。已核验[映像与签名完整性](verification.md)。本次没有使用 Developer ID，没有上传、公证或公开发布。

## macOS 0.1.2

修复检出中断后重启可写、复核失败后提交选择丢失、工作副本管理锁判断、未纳管子目录浏览和历史差异。UTF-16 源码中未清理的冲突标记会阻止提交，复合冲突会分别展示来源，无法判定时保留现场。使用本地双副本、回环 HTTPS 和大型工作副本复测。工作副本锁定期间仍可看差异，检查其他客户端与未完成操作后再刷新。解除锁后若仍有未完成目录，核对后可点击更新至 HEAD，补齐之前不能提交或还原。

## macOS 0.1.1

修复部分 C# 文本在本地改动与历史中被标记为二进制的问题，覆盖 SVN 二进制 MIME 标记、UTF-16 和含中文注释的 GBK 示例。退出旧版本后打开新版，重新选择文件即可查看。预览不会改写文件、编码或仓库属性。该修复未改变 SVN 冲突处理。Windows 和 Linux 现有归档仍为 0.1.0。

## 安装与诊断

| 系统 | 产物 | 验证方法 |
| --- | --- | --- |
| macOS 13+，Apple Silicon | VSCTree-0.2.0-macOS-arm64.dmg | 将 VSCTree.app 拖到 Applications 后运行 `/Applications/VSCTree.app/Contents/MacOS/vsctree --probe` |
| Windows x64 | VSCTree-0.1.9-Windows-x64.zip | 完整解压，进入 VSCTree 后在 PowerShell 运行 `.\vsctree.exe --probe 2>&1 \| Out-String` |
| Linux x86_64 | VSCTree-0.1.9-Linux-x86_64.tar.gz | 用 tar 解压并进入 VSCTree，运行 `./vsctree --probe` |

发行包不需要系统安装 SVN。Linux 桌面需 glibc、可用的 X11 或 Wayland 会话、OpenGL 驱动、中文字体和适用的文件对话框服务，保存密码还需 Secret Service。Windows 使用系统凭据服务。无法访问安全存储时使用临时凭据。

- 用 SHA-256 校验发布文件。macOS 可在产物目录运行 `shasum -a 256 -c *.dmg.sha256`，Linux 可运行 `sha256sum -c *.tar.gz.sha256`。Windows 用 `Get-FileHash .\VSCTree-0.1.9-Windows-x64.zip` 与附带的 .sha256 文本比对。
- Windows 的 svn.exe 受系统活动代码页限制。如果文件名无法编码，请停止写入并换用支持相应字符的环境。应用会在提交前拦截不可无损编码的长路径清单。详情见源码树 docs/windows.md。
- `--probe` 应返回包内 SVN 路径和版本。再用 `--status /path/to/working-copy` 核对改动。若报告缺少内置工具，请从完整归档重新安装。保留 Windows 和 Linux 包内的 `vsctree-bundle` 文件，即使 svn 子目录缺失，也会阻止应用回退至用户 PATH。
- TLS 失败时检查系统时间、域名、证书链和受信根版本。应用不自动接受无效证书。程序集成独立的 CA 集合，系统信任的私有 CA 可能不在其中。
- 本地 macOS 构建默认使用 ad hoc 签名，未公证，分发到其他机器后可能被 Gatekeeper 拒绝。请使用可信构建机本地构建或等待已签名、公证的版本。Windows 预览包未做 Authenticode 签名。

## 从源码构建

在项目根目录运行。使用 Rust 1.101.0、Cargo.lock、Python 3.9+ 和 curl。macOS 需 Xcode 命令行工具、GnuPG 和 OpenSSL。Linux 需 C/C++ 编译工具、Perl、GNU make、GnuPG、OpenSSL、unzip、pkg-config，以及 zlib、Expat、libcrypt、D-Bus 和桌面开发包。具体 Ubuntu 依赖见 `.github/workflows/desktop.yml`。Windows 原生构建使用 MSVC x64 工具链。使用 `GPG` 指定已有 gpg 绝对路径。

```sh
tools="$(python3 -B packaging/build_svn.py)" || exit 1
export PATH="$(printf '%s\n' "$tools" | tail -n 1)/bin:$PATH"
cargo test --locked --workspace
python3 -B packaging/package.py
```

Windows 在 PowerShell 中执行以下命令。

```powershell
$tools = py -3 -B packaging/build_svn.py | Select-Object -Last 1
if ($LASTEXITCODE) { throw "SVN build failed" }
$env:Path = "$tools\bin;$env:Path"
cargo test --locked --workspace
py -3 -B packaging/package.py
```

单独运行最后一条命令即可构建应用并封装。脚本自动执行 `cargo build --release --locked -p vsctree`，也可用 `--binary` 指定已构建的 VSCTree。默认输出目录为 dist，已有同名产物时使用 `--output` 指定新目录。可信构建缓存位于 target/packaging，用 `--cache` 指定新目录可从头构建。首次下载验证后可离线复用。

### 从 macOS 交叉构建

准备 Zig 0.14.1 完整发行目录和对应的 Rust 目标。Linux 脚本还需能从同一工作目录执行 x86_64 Linux 程序、传递参数并支持子进程的启动脚本。Windows 可通过 `--wine` 指定 Wine 路径以验证解压后的 ZIP。以下命令中的绝对路径按本机设置。

```sh
rustup component add llvm-tools-preview
rustup target add x86_64-unknown-linux-gnu x86_64-pc-windows-gnu
cargo fetch --locked --target x86_64-unknown-linux-gnu
cargo fetch --locked --target x86_64-pc-windows-gnu
python3 -B packaging/cross-linux.py --zig /path/to/ziglang/zig --runner /path/to/linux-runner
python3 -B packaging/cross-windows.py --zig /path/to/ziglang/zig --wine /path/to/wine
```

默认输出分别位于 dist/linux 和 dist/windows。Linux 应用链接 glibc，包内 SVN 静态链接 musl 及 `packaging/linux-static.lock` 固定的 zlib 和 Expat。可在 Licenses/ELF.txt 核查动态依赖。Windows 交叉构建使用 GNU 目标，另附 PE 导入表报告。各平台原生 CI 使用上面的原生构建流程。

本轮 Linux 启动脚本采用 Blink 的非 JIT 模式和 Debian 12 的 glibc 2.36。示例中的 sysroot 为已解开的 libc6 amd64 包目录，lib64/ld-linux-x86-64.so.2 软链接指向 `../lib/x86_64-linux-gnu/ld-linux-x86-64.so.2`。将脚本保存为可执行文件。

```sh
#!/bin/sh
export LD_LIBRARY_PATH=/lib/x86_64-linux-gnu
exec /path/to/blink -m -j -L /dev/null -C ":/path/to/sysroot" "$@"
```

### 组成与许可

- macOS 和 Linux 使用 `packaging/sources.lock` 的 SHA-256 锁定来源，另用独立的 GnuPG 公钥目录检查 Apache Subversion 归档的四个签名指纹。更新版本时，先与 Apache 发布密钥核对，再更新锁和签名列表。对照 https://subversion.apache.org/download.cgi 和 https://www.apache.org/licenses/LICENSE-2.0 。
- `packaging/compile-svn.sh` 编译 SVN、APR 1.7.6、APR-Util 1.6.6、serf 1.3.10、OpenSSL 3.6.5、SQLite 3.55.0。禁用 SVN 自带的明文密码保存、Keychain、GPG 代理和其他桌面口令提供者，由应用处理认证。macOS 的 Helpers/svn 和 Helpers/svnversion 静态链接所需组件，只加载系统库。Contents/Frameworks 预留给额外动态库，当前无需第三方 dylib。Contents/Resources 存放 CA 集合和 Licenses。svnadmin 与 svnlook 只供测试使用。
- Windows 从 https://www.visualsvn.com/downloads/ 获取锁定散列的 Apache 命令行包，保留依赖 DLL 和其 Licenses。公开发布前核查 Microsoft VC++ 运行库再分发授权。Windows 和 Linux 均将引擎置于 svn/bin，证书置于 svn/ssl/cert.pem。
- Licenses 中提供依赖许可、适用的 Apache NOTICE、MPL 2.0、目标平台 Cargo 元数据和许可文本、Rust 标准库版权清单、Cargo.lock 与原生依赖下载地址和 SHA-256。字体许可包括 OFL 和 Ubuntu Font Licence。Cargo 清单为目标平台解析结果，可能包含仅在构建和测试时使用的依赖。CA 数据来自 https://curl.se/docs/caextract.html 。公开发行前应复核锁定依赖的更新、第三方许可及必要的源代码提供方式。

### macOS 签名与公证

`--identity` 接受钥匙串内已有的 Developer ID Application 身份。脚本先签署辅助程序，再签应用和 DMG。正式身份启用安全时间戳，应用和 CLI 使用 Hardened Runtime。仅显式提供 `--notarize-profile` 才会把归档发送给 Apple 公证服务，需已有 notarytool 钥匙串配置。流程先公证和装订应用，再生成、公证和装订磁盘映像。脚本不会创建证书、保存账号口令或发布下载链接。

```sh
python3 packaging/package.py --output dist/signed \
  --identity "$DEVELOPER_ID_APPLICATION" --notarize-profile "$NOTARY_PROFILE"
```

### 验证范围

封装脚本在私有临时目录中移除 PATH 上的 SVN，运行 `--probe`，并对测试仓库进行两次格式 31 检出、选择性提交、更新、日志、svnlook、混合版本和更新后的单一版本核对。路径含空格与 @，在代码页允许的情况下也包含中文。macOS 与 Linux 另测本机 TLS 的未知签发者拒绝和显式测试 CA 握手。完整 Apache DAV 认证用例在 macOS 上执行，见源码树 docs/https.md。

| 环境 | 实测范围 |
| --- | --- |
| macOS 27.3.1 arm64 | 源码构建、包内探测、临时签名和映像校验，只读挂载后执行内置 SVN |
| Linux x86_64，Blink | ELF 依赖、包内探测、本地仓库与 TLS 验证，确认选择提交和版本范围。0.1.0 另运行过 Rust 工作区测试，主程序测试逐个进程执行 |
| Windows x64，Wine | 检查程序、svn、svnversion 和依赖 DLL 的架构与导入表，中文环境中解压验证包内 SVN、两个工作副本、提交、更新、日志、svnlook 和应用状态。0.1.0 另在 CP1252、CP936 下运行过引擎测试 |

常规测试跳过大规模数据用例，详情见源码树 docs/performance.md。尚未完成 macOS 13 干净机器、Developer ID、公证和 Gatekeeper 放行、原生 Windows/Linux 安装及图形会话验收。持续集成脚本仅保留构建产物，不公开发布，远程执行结果待确认。
