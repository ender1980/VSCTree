# VSCTree 技术开发手册

[项目入口](../README.md) · [开发计划](development-plan.md) · [架构与数据规则](architecture.md) · [实测记录](verification.md)

## 1　准备开发环境

根目录是 Rust 2024 工作区。已验证 Rust 1.101.0、egui / eframe 0.38.1、Subversion 1.15.0、Apple Git 2.54.0。Git 测试与功能需要本机 Git，可设置 VSCTREE_GIT 指向绝对路径。使用已安装的 rustup、Cargo、rustfmt、Clippy、Python 3.9+ 和平台编译工具。macOS 需要 Xcode 命令行工具、GnuPG、OpenSSL、curl 和 unzip。Windows 与 Linux 的工具链、图形依赖和交叉构建详见[分发指南](release.md)及[原生构建流程](../.github/workflows/desktop.yml)。

首次在项目根目录运行下面的命令。构建脚本向工作目录下载锁定的源码和材料，不安装系统 SVN。已有受信的 SVN 1.15+、svnversion、svnadmin、svnlook 时，可把它们的 bin 目录加入 PATH，跳过编译私有工具的两行。工作台从 svn 所在目录读取配套的 svnversion。缺少它时仍可查看变更，版本范围显示未知。发行包内置两者。

```sh
source "$HOME/.cargo/env"
cargo fetch --locked
build_output="$(python3 -B packaging/build_svn.py)" || exit 1
export PATH="$(printf '%s\n' "$build_output" | tail -n 1)/bin:$PATH"
svn --version --quiet
svnadmin --version --quiet
svnlook --version --quiet
svnversion --version --quiet
cargo run --locked -p vsctree -- --probe
```

开发基线为 Apple Silicon，最低版本由 [.cargo/config.toml](../.cargo/config.toml) 和打包器共同指定为 13.0。使用自定义环境变量时应在验收前检查主程序、svn 和 svnversion 三个 Mach-O 文件的 `LC_BUILD_VERSION`。不要将开发机的整个工具链目录带入应用。

## 2　运行一个可销毁的样例

Git 见[本地裸库和双克隆](git.md)与[建库程序](../crates/svn/examples/git_lab.rs)。下文演示 SVN。\n\n本机已准备可直接打开的[双副本样例](local-lab.md)。重复完整的 r1–r7 流程时，在新目录执行 [local_lab](../crates/svn/examples/local_lab.rs)。以下两文件版本便于手工制造同行冲突。

以下命令在 macOS 或 Linux 的临时目录中建库并检出两份副本。临时目录里修改的两个文件都是真实文件。路径用变量保存，关闭窗口后仍可在同一终端核对。仓库和设置不会写入用户项目。

```sh
demo="$(mktemp -d)"
export VSCTREE_HOME="$demo/settings"
export VSCTREE_SVN="$(command -v svn)"
svnadmin create "$demo/repo"
url="$(python3 -c 'from pathlib import Path; import sys; print(Path(sys.argv[1]).resolve().as_uri())' "$demo/repo")"
mkdir "$demo/initial"
printf 'left\n' > "$demo/initial/one.txt"
printf 'right\n' > "$demo/initial/two.txt"
svn import --config-dir "$demo/config" --non-interactive -m "Initial revision" "$demo/initial" "$url"
for name in A B; do
  svn checkout --config-dir "$demo/config" --compatible-version 1.8 --store-pristine yes "$url" "$demo/$name"
done
printf 'selected\n' > "$demo/A/one.txt"
printf 'local only\n' > "$demo/A/two.txt"
cargo run --locked -p vsctree -- --status "$demo/A"
cargo run --locked -p vsctree -- "$demo/A"
```

在 A 中仅提交 one.txt，说明填写“选择性提交”。关闭应用后运行以下命令。期望 r2 只修改 one.txt，A 仍有一项改动，状态栏与命令行分别显示“混合版本 r1–r2”和 `Mixed r1–r2`。B 的 one.txt 与服务器在同一行产生两份不同内容。在 B 中点击“更新”可演练[三方合并](assets/merge.png)。

```sh
svnlook changed -r 2 "$demo/repo"
cargo run --locked -p vsctree -- --status "$demo/A"
printf 'other choice\n' > "$demo/B/one.txt"
cargo run --locked -p vsctree -- "$demo/B"
```

## 3　代码地图与改动方式

| 入口 | 维护职责 | 关键验证 |
| --- | --- | --- |
| [main.rs](../src/main.rs) · [platform.rs](../src/platform.rs) | 引擎探测、命令行、窗口启动、原子设置、凭据、写锁、恢复标记和外部工具 | 路径可重定位，程序损坏时停止，恢复记录没有源代码 |
| [state.rs](../src/state.rs) · [jobs.rs](../src/jobs.rs) | 会话和状态转换、后台命令、取消、回执、错误与复扫 | [控制器测试](../src/tests.rs) 检查切换、迟到结果、草稿、恢复和分页 |
| [ui.rs](../src/ui.rs) · [dialogs.rs](../src/dialogs.rs) | 工具栏、可调整三栏、文件虚拟列表、右键、键盘、检出、复核和设置 | [窗口测试](../src/ui_tests.rs) 注入真实 egui 输入与 AccessKit 操作 |
| [vsctree-views](../crates/views/src/lib.rs) | 差异行对齐、历史、冲突块和结果编辑，返回用户意图 | 组件测试核对行号、复制来源、显式复核和键盘焦点 |
| [vsctree-svn](../crates/svn/src/lib.rs) | 类型、工作副本、查询、提交、还原、合并、子进程与 XML | [真实仓库测试](../crates/svn/tests/real_svn.rs) 和 [HTTPS 测试](../tests/https.rs) |
| [Git 引擎](../crates/svn/src/git/mod.rs) | 工作树、对象、暂存、选择提交、分支和同步 | [真实 Git](../crates/svn/tests/real_git.rs) · [Git 全窗口](../src/ui_tests/git.rs) · [本机 HTTPS](../tools/git-https-lab.py) |\n| [打包入口](../packaging/package.py) · [包内验证](../packaging/smoke.py) | 固定工具、校验路径、证书、许可、签名、便携归档与安装映像 | 禁止借助 PATH 上的 svn 完成发行包冒烟测试 |

增加一项写操作时，先在引擎中明确输入、边界、复核条件和失败含义，再接入 `Write`、`execute` 与 `Desktop::receive`。界面只构造意图，避免重复实现 SVN 规则。补充两种语言、权限和冲突状态。测试至少覆盖成功、用户取消、复核后文件变化与失败后复扫。涉及桌面事件时再补全窗口测试。

## 4　配置与本地数据

| 变量或文件 | 用法 |
| --- | --- |
| `VSCTREE_HOME` | 覆盖设置目录，必须为绝对路径。默认使用 directories 的 ProjectDirs。测试和用户配置应分离 |
| `VSCTREE_SVN` | 源码开发模式指定受信 CLI 的绝对路径。发行包不会用它覆盖内置引擎 |
| `VSCTREE_TEST_SVN`、`VSCTREE_TEST_SVNADMIN`、`VSCTREE_TEST_SVNLOOK` | 分别覆盖测试工具。未设置时从 PATH 查找 |
| `VSCTREE_TEST_WC_LOCK` | 可选，指定 SVN 测试程序 wc-lock-tester 的绝对路径。仅在新建临时库模拟遗留管理锁。Unix 默认测试另用第二个客户端真实持锁 |
| `VSCTREE_TEST_KDIFF3` | macOS 专项测试使用的已验证 KDiff3.app 绝对路径，普通测试不依赖该应用 |
| `VSCTREE_CACHE`、`GPG` | 打包器的构建缓存和 GnuPG 程序。独立运行 build_svn.py 时用 `--cache` 参数指定相同目录 |
| `settings.json` | 近期工作副本根、语言、缩放、窗口大小和外部工具路径。以临时文件替换。密码、说明、合并草稿不在其中 |
| `*.lock`、`*.pending` | 根路径摘要派生的进程锁与未核对写入记录。锁文件存在不等于当前持锁。不要删除 pending 来跳过核查 |
| `svn/` | 每个 SVN 子进程单独建立临时配置。正常退出后清理。异常退出时，诊断前先确认没有命令在执行 |

外部合并工具要在工作副本之外，并且来源可信。通用可执行程序按顺序接收旧基线、本地、传入和当前编辑结果四个临时文件，结束编辑时将结果写入第四个文件并返回 0。KDiff3 可选择应用包或程序本身，调用方式为 `kdiff3 --auto --config CONFIG BASE LOCAL INCOMING -o RESULT`。输出目标事先不存在，未保存时保留草稿。外部结果与已有手工修改不同时先确认导入，之后重新复核再保存。还原不会另存源代码。

## 5　自动化和封装

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace
cargo test --locked --release --workspace
cargo test --locked --release -p vsctree-svn --test real_svn -- --ignored --test-threads=1 --nocapture
VSCTREE_DAV_SVN_BIN="$(dirname "$(command -v svn)")" bash tools/https/run.sh
cargo build --locked --release -p vsctree
python3 -B packaging/package.py --binary target/release/vsctree --output "$(mktemp -d)"
```

HTTPS 命令要求前述打包工具目录含 `ssl/cert.pem`。如使用其他工具，按[HTTPS 说明](https.md)准备临时服务端。大型测试需要本地可写空间，常规回归默认跳过这两项、[Git 十万文件](performance.md)、Git 与 SVN 的独立 HTTPS、macOS 私有钥匙串、有限容量磁盘与真实 KDiff3 测试。macOS 上的 `tools/https/run.sh` 会依次执行 SVN 适配层和桌面认证两项。后者只操作测试进程新建的独立钥匙串文件，关闭交互弹窗。在 macOS 图形桌面运行 `bash tools/appkit-lab.sh` 检查[文件树、目录面板、键盘提交、更新、三方冲突、还原和输入协议](desktop-0.1.8.md)。设置私有 DAV 路径后同一脚本会运行真实 HTTPS 和过期证书场景。该程序仅链接到独立的 target/appkit-lab 目录。KDiff3 配置和复现步骤见[专项记录](desktop-0.1.4.md)。首次获取全部依赖后，Cargo 命令可加 `--offline`。按模块运行可用 `-p vsctree-svn`、`-p vsctree-views`、`-p vsctree --bin vsctree`，并行构建时用不同的 `CARGO_TARGET_DIR` 避免输出锁争用。

在 macOS 上对发行包执行[首次扫描对照](performance.md)时，使用以下命令。它会创建一个 2 GiB 临时 APFS 映像，另需容纳十万路径工作副本和本地库。每组各挂载两次，不清空整机缓存。脚本会检查 5000 个变更路径、版本范围和开销阈值。手工触发 CI 时，`large_fixture` 选项包含该检查。

```sh
python3 -B tools/desktop-lab.py dist/VSCTree.app/Contents/MacOS/vsctree status --runs 20
```

[桌面故障与性能验证](desktop-lab.md)给出整窗中断、受限磁盘和 20 轮采样命令。ui-smoke 还支持测试专用副本的更新与恢复，打包时不要启用。仅在临时副本上进行截图验证。下面的命令只读取自身窗口帧缓冲区，写出新的 PPM 文件后退出。可把 commit 换成 history、checkout、tree、settings，省略则是主界面。用 `VSCTREE_SCREEN=tree VSCTREE_TREE_FILE=src/Logic.cs` 可在真实列表中展开父目录并预览文件。输出可能包含工作副本路径和内容，不要添加真实项目截图。单独的编译目录避免误封装该功能。

```sh
VSCTREE_SCREEN=commit VSCTREE_FRAME="$demo/commit.ppm" CARGO_TARGET_DIR=target/render-check \
  cargo run --locked -p vsctree --release --features ui-smoke -- "$demo/A"
```

打包器默认写入 dist，同名应用或归档存在时用 `--output` 指向新目录。正式签名、公证、平台依赖与权限条件见[发布说明](release.md)。

安装后验证可携带 [installed-macos.sh](../tools/installed-macos.sh)、DMG、校验和及 r7 样例快照在目标机器运行。脚本只操作自己的临时副本。先在有 svnadmin 的开发机制作快照，目标系统无需 Rust、Python 或独立 SVN。正式包检查在脚本名称后、映像路径前加 `--release`，当前临时签名的开发预览包应被拒绝。

```sh
(
  set -eu
  lab="$(mktemp -d)"
  trap 'rm -rf -- "$lab"' EXIT
  svnadmin hotcopy local-svn/repository "$lab/snapshot"
  bash tools/installed-macos.sh dist/VSCTree-0.2.0-macOS-arm64.dmg "$lab/snapshot"
)
```

用以下命令单独复测[状态图标](ui-testing.md)、[目录导航与更新中断](desktop-0.1.8.md)。后两项要求有图形会话，使用自动新建的临时仓库。collision 模式在测试副本内增加与传入内容相同的未纳管文件，以验证客户端保留树冲突并禁止勾选。不要给这些脚本传入业务副本。

```sh
cargo test --locked --offline -p vsctree --bin vsctree -- status_badges tree_expands tree_refresh keyboard_disclosure compact_tree
cargo build --locked --offline --release -p vsctree --features ui-smoke --target-dir target/render-check
python3 -IB tools/desktop-lab.py target/render-check/release/vsctree interrupt
python3 -IB tools/desktop-lab.py target/render-check/release/vsctree collision
```

## 6　故障定位

| 表现 | 处理 |
| --- | --- |
| `.cs` 仍显示二进制 | 先打开[样例 A](local-lab.md) 的 Player.cs 对照，再检查实际文件的 BASE 与工作副本编码。两侧都需要能无损解码。查看[源码预览条件](architecture.md)，不必为了预览修改仓库的 MIME 属性。超限与二进制是不同提示 |
| `--status` 列出 Normal、Added 或 Deleted，窗口显示属性、移入或移出 | 命令行逐行打印 SVN 的节点状态，窗口还使用属性、移动关系和冲突字段。可对同一副本运行 `svn status --xml --ignore-externals` 查看完整字段。提交以窗口复核清单为准 |
| 启动失败或缺少引擎 | 先运行包内主程序的 `--probe`。确认体系结构、包目录和许可材料齐全。开发模式再核对 SVN 是否含 ra_serf 和 ra_local |
| 副本版本未知 | 先检查管理锁或未完成的目录，再检查内置 svnversion。开发环境需将其放在 svn 同目录。恢复后刷新。状态栏的版本范围只代表本地副本 |
| 设置无法读取 | 退出应用后先保留损坏的 settings.json，用全新临时 VSCTREE_HOME 验证启动。不要清空包含恢复标记的整个目录 |
| 提交中断、显示“核对上次写入” | 检查日志的修订号、作者、路径及内容，再核对本地状态。确认后点击“我已核对，重新扫描”。这个动作不会重新提交 |
| 检出被取消或目标非空 | 保留目标目录。已有 .svn 时打开副本检查状态和历史，核对后再恢复写入。已有业务文件的目录不可作为重试目标 |
| 磁盘写满 | 先释放副本和配置所在卷的空间，重新打开并核对写入前后内容。若出现管理锁，先确认其他写入均已结束，按 SVN 的恢复流程处理，不要删除 .svn 或 .pending |
| 更新中断，目录显示未完成 | 检查正在操作的其他客户端和未完成写入。若遗留 SVN 管理锁，使用可信客户端按 SVN 流程处理，再刷新并核对。点击更新会将整个副本补齐到 HEAD |
| 找不到已保存的密码 | 核对账号、仓库路径和端口。0.1.6 已修复地址末尾有斜线时的读取问题。若钥匙串锁定可取消，或取消勾选保存后只在本次会话使用 |
| 远程证书或权限错误 | 核对地址、证书链、系统时间、内置 CA 集合和账户权限。仅在明确选择时保存密码。禁止跳过 TLS 校验 |
| 冲突无法写回 | 核对工作文件和辅助文件是否变化。复合冲突、复杂树冲突及不支持的编码交给受信 SVN 工具处理，返回后刷新 |
| 文件锁、工作副本格式或路径异常 | 先检查其他客户端、格式 31/32、稀疏目录、外部定义和 Windows 代码页。应用不会自动升级、强制解锁或执行 cleanup |
