# VSCTree 0.1.4 桌面回归

[实测矩阵](verification.md) · [窗口测试](ui-testing.md) · [测试清单](verification-0.1.4.txt) · [本地样例](local-lab.md)

在 macOS 27.3.1、Apple Silicon 上使用隔离配置和临时仓库。先复现问题，再修复并执行相同用例。读写工作副本使用随应用打包的 SVN 1.15.0。

## 从安装映像独立运行

在 macOS 27.3.1 上只读挂载 DMG，将应用复制到含中文和空格的临时路径，卸载映像后再运行。校验了程序签名完整性、证书包和 SVN NOTICE。测试进程单独设置 HOME，PATH 指向空目录。程序定位到复制后的 Helpers/svn，两个全新检出均为格式 31 且保存原件。

在临时仓库中修改两项，只提交 notes.txt 至 r8，更新第二个工作副本后核对 notes.txt、未选的 Logic.cs 和两份副本状态。真实样例库和导入脚本的仓库快照仍为 r7。该验证确认了相对安装路径和本地读写。它未覆盖干净的 macOS 13 和首次下载的 Gatekeeper 检查。

[独立脚本](../tools/installed-macos.sh)只依赖系统命令、DMG、相邻的 .sha256 和可信的 r7 样例快照。仅在准备快照的机器需要 svnadmin。不要使用业务仓库。

```sh
lab="$(mktemp -d)"
svnadmin hotcopy local-svn/repository "$lab/sample"
svnadmin verify --quiet "$lab/sample"
bash tools/installed-macos.sh dist/0.1.4/VSCTree-0.1.4-macOS-arm64.dmg "$lab/sample"
```

## 选择性提交与辅助功能

用同一文件分别在工作台与提交窗口显示复选框。原先，向弹窗后面的复选框发送 AccessKit 点击请求仍能改动工作台的选择。对同名控件的操作可能落到错误的列表。

- 弹窗出现后，后台面板保持绘制，暂停接收输入，并在无障碍树中隐藏。提交窗口独立标为模态对话框。用弹窗出现前记录的复选框和过滤框标识发送点击及设值，两处数据均保持原值。弹窗内勾选可用，取消后恢复原选择。关闭后后台控件重新可操作。
- 通过双语悬停提示和 AccessKit 描述解释未纳管、冲突、未完成、工作副本管理锁、待核对写入、空选择与空说明等禁用原因。检出、账号、密码及提交说明输入框和可见标签关联。复核前仍检查实际路径、内容和关联影响。
- 在真实仓库中选择乙，填写说明，复核后从外部修改乙。再次确认提交时操作被拒，勾选和说明保留，仓库仍为 r1。另一用例按键盘流程提交甲，仓库仅改变甲，乙保留本地字节。

![本地 A 的提交窗口只选择 Player.cs，未纳管的 scratch.cs 不可勾选，说明为空时不能复核](assets/selection-modal.png)

### macOS 原生控件与中文输入

在独立测试程序中直接读取本进程 NSView 对外提供的辅助功能树。原先，聚焦的预览行通过带选中值的按钮表达，macOS 将它映射为已勾选的 AXCheckBox。此时真实提交复选框仍为 0，导致同一文件有两个相互矛盾的状态。修复后，原生树中 Player.cs 的预览行是 AXButton，帮助文本说明“当前预览”，提交复选框单独显示路径、修改状态和未勾选值 0。

[AppKit 驱动](../tools/appkit-lab.m)对真实窗口执行辅助功能点击，将 Player.cs 勾选值变为 1，打开提交弹窗并核对模态标志、说明标签、禁用原因与后台不可见。用 NSTextInputClient 发送预编辑文本 zhong，检查候选定位矩形在窗口内，再确认“中”仅进入说明一次。复核按钮可用，未触发提交。取消后原勾选保留，svnlook 核对仓库为 r7，A 仍有 5 项改动与 0 冲突。

从根目录执行 `bash tools/appkit-lab.sh`。该[脚本](../tools/appkit-lab.sh)在临时目录另建双副本，单独编译并链接测试程序。测试不控制其他应用，不更改系统输入法或辅助功能设置。自动化覆盖原生控件和输入协议，真实拼音候选窗、按回车选词及 VoiceOver 朗读仍需人工核验。

## HTTPS 账号与密码

检出时切换用户名曾保留上一个账号的密码和保存授权。现在修改用户名会立即清除两者，修改仓库地址会重置整组登录信息。密码编辑框按地址和用户名隔离，绘制后清空编辑撤销历史。凭据保存只授权一次。已有会话在新的登录窗口被取消时保持原状。

[独立进程用例](../src/ui_tests.rs)为测试子进程注入 keyring 模拟后端。模拟读取被拒后可取消，写入被拒后保留弹窗并取消保存勾选。再次点“应用”仅用于当前会话，重新勾选才发起新的保存请求。验证了请求次数、设置文件和无障碍树中的敏感字段。另用[真实回环 HTTPS](https.md)检查服务端登录和证书。

本用例没有操作用户的钥匙串。实际系统解锁、拒绝及授权弹窗仍需在专用测试账户中验收。

## 外部三方合并

![设置中选择外部合并工具的示例，图中为示例安装路径](assets/settings-merge.png)

在“设置 → 外部合并工具”中选择工作副本外可信的 KDiff3 应用或可执行程序。文本冲突可直接用内置编辑器处理，KDiff3 为选装程序。上图使用测试设置里的示例路径。两张图均来自启用 ui-smoke 的开发构建。

| 测试 | 操作与独立检查 |
| --- | --- |
| 真实 KDiff3 1.12.6 arm64 | 用旧基线、本地和传入的三份临时输入合并互不重叠的行。输出同时保留首行本地修改和末行远端修改 |
| 真实冲突窗口中断 | A 和 B 修改同一行，B 提交 r2，A 更新后存在冲突。测试程序只观察自己启动的 KDiff3，确认出现 600 × 432 主窗口后终止该子进程。工作文件逐字节未变，编辑草稿仍在，SVN 仍报一项冲突，仓库仍是 r2。临时目录已清理 |
| 确定性工具夹具 | 模拟带空格的 KDiff3.app 路径与成功输出，检查参数顺序、三份输入和全新输出目标。先选择“保留草稿”，再次调用后选择“导入结果”。导入后仍需勾选已检查、复核和确认保存。仅最后一步解除冲突，仓库仍为 r2 |
| 通用协议 | 已覆盖等待式工具、macOS diff3、写入一半后失败、来源改变和未确认结果。通用程序接收当前草稿，KDiff3 从三方源文件重新合并 |

KDiff3 从 KDE 提供的只读映像运行，未安装或随 VSCTree 分发。DMG 的 SHA-256 为 `e80b3a304a6896d6906a930e72b0760bbd6d6dcb3392c842e15f14867c28f136`，已对照 Homebrew cask 并检查应用签名，团队为 K Desktop Environment e.V.（5433B4KXM8）。测试期间 Qt 报告挂载映像沙箱扩展与临时配置路径监听警告，两类真实行为均按预期完成。自动化没有操作 KDiff3 窗口中的手工保存按钮。

### 单独复现

需要 macOS 图形会话、swiftc、已获得的可信 KDiff3.app 和[开发环境](development.md)。第二组在子 shell 中指定临时用户目录，避免改变后续命令的配置。KDiff3 的实际位置可按环境替换。

```sh
export VSCTREE_TEST_SVN="$PWD/dist/VSCTree.app/Contents/Helpers/svn"
cargo test --locked --offline -p vsctree --bin vsctree -- \
  changing_account locked_credential kdiff3_bundle commit_modal disabled_commit
(
  qa="$(mktemp -d)" || exit 1
  trap 'rm -rf -- "$qa"' EXIT
  export VSCTREE_TEST_KDIFF3="/Applications/kdiff3.app"
  export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
  export HOME="$qa" CFFIXED_USER_HOME="$qa" TMPDIR="$qa/tmp"
  export XDG_CONFIG_HOME="$qa/config" XDG_CACHE_HOME="$qa/cache" LC_ALL=en_US.UTF-8
  mkdir -p "$TMPDIR" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME"
  cargo test --locked --offline --release -p vsctree --bin vsctree -- native_kdiff3 --ignored --nocapture
)
```

[测试驱动](../tools/kdiff3-window.swift)只在该专项中编译。它核对应用身份、窗口所属进程与参数中的临时路径，不控制其他窗口，不发送键盘或鼠标事件。若缺少 KDiff3，常规工作区仍会执行确定性工具夹具。
