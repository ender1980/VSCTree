# VSCTree 0.1.7 原生窗口与真实仓库验收

[开发手册](development.md) · [验收矩阵](verification.md) · [本地双副本](local-lab.md) · [测试清单](verification-0.1.7.txt)

2026 年 12 月 30 日在 macOS 27.3.1、Apple M6 上运行。每次演练重新执行 `svnadmin create`，创建独立仓库、工作副本、HOME 和配置目录。长期样例保留在 r7。测试中没有向用户的业务仓库写入，也没有改变系统证书信任或输入法设置。

## 复现与修复

| 复现场景 | 修复前 | 复测 |
| --- | --- | --- |
| 同一库检出至 alpha/project/trunk 和 beta/project/trunk | 两个按钮都叫 trunk，须悬停检查完整路径 | [工作台](../src/ui.rs)显示最短可区分路径，侧栏、菜单和当前标题共用。切换后只恢复对应的勾选，移除另一条记录后回到 trunk |
| 地址栏输入大写小写混合的 `FiLe:///` | 可以检出，却没有本地仓库写入可能运行钩子的提示 | [检出弹窗](../src/dialogs.rs)按协议名忽略大小写。保留本地提示，不出现账号密码栏。拒绝非空目录时原有文件内容未变 |
| 在 880 × 560、200% 缩放下将焦点移到 HTTPS 检出按钮 | 英文窗口逻辑高度 280，按钮下沿位于 424.625。即使获得焦点，仍在窗口之外 | 弹窗焦点改变时滚动到目标。中英文控件均可见，Tab 能回到地址栏，未改变焦点时可以手动滚动。原生窗口另以 200% 实测了证书错误返回路径 |
| 五项本地变化中含一个未纳管文件，只选 Player.cs | 复核窗口只统计其他可提交项，显示三项，实际会留下四项 | [写入计划](../crates/svn/src/plan.rs)按工作台快照计算影响清单以外的所有行。目录删除涉及的隐藏后代不参与减法。提交和还原测试都保留未纳管项，未改动传给 SVN 的目标清单 |

## 原生窗口如何核对

[脚本](../tools/appkit-lab.sh)把 [AppKit 测试驱动](../tools/appkit-lab.m)单独链接到测试程序。[启动器](../tools/appkit-lab.py)把程序和发行包中的 svn、svnversion 放在临时应用目录，清空可执行程序搜索路径，核对 `--probe` 指向临时应用内部。测试仅向本进程的窗口发送辅助功能请求、输入协议调用和按键事件。测试代码与临时 CA 不进入交付物。

1. 从欢迎页打开检出弹窗。每个成功场景均从没有偏好文件的独立配置开始。核对缺少地址与目录时的禁用原因、本地提示或 HTTPS 账号字段、点击检出、工作台版本、设置中的根路径和仓库 UUID。通过 `svn info --xml` 确认格式 31、保存原件，逐字节对比样例。
2. 在系统目录面板中验证仅允许单选目录。第一次取消，不记录最近项目。另开窗口选中 A/src，应用只登记根目录 A。检出表单使用“本地仓库”和“选择”分别接收仓库根与含中文、空格的空目录。核对自动生成的 file URL、根检出的 UUID、版本和 trunk/Player.cs 字节。随后也从命令行传入 A/src。在 A 的实际辅助功能树里读取 `Player.cs` 的 BASE 和工作副本，分别看到 `speed = 1` 与 `speed = 2`。该文件使用 UTF-16LE、CRLF，SVN 属性为 `application/octet-stream`。另检查 `scratch.cs` 不可勾选且有原因。先选 Player.cs、再选 Logic.cs、最后取消 Logic.cs，提交计数依次为 1、2、1。
3. 打开提交窗口，核对模态隔离与必填说明。发送预编辑串 `zhong`，检查候选位置位于本窗口内，确认落字“中”只出现一次。取消后重开，勾选和草稿保留。复核显示一条受影响路径、四项其他改动，点击确认。
4. 用 `svnlook youngest`、`log`、`changed`、`cat` 确认只产生 r8，日志为“中”，唯一变更为 `U   trunk/Player.cs`，内容与 A 的原始字节相同。四个排除文件与提交前逐字节一致。A 显示混合版本 r7–r8。再用 B 的原生更新弹窗更新，得到 r8、零改动和零冲突。
5. 让 B 同时修改 notes.txt 和 src/Logic.cs。向测试窗口的 NSView 发送空格、⌘Return、Tab、字母 k 和 Return，经过选择、填写、复核与确认。按 Tab 时只读取辅助功能树观察当前焦点。检查 r9 日志为 k，唯一改动为 notes.txt。Logic.cs 的仓库值仍为 5，B 的本地值仍为 12。
6. 用包内 SVN 将 B 的 Logic.cs 单独提交为 r10。在 A 的更新弹窗确认同步。三方区分别显示旧值 5、本地 8 和传入 12。冲突标记未清除时，检查框与复核按钮均禁用。将结果编辑为 10，勾选已检查，进入复核后取消。再次进入时磁盘上仍是含标记的文件。确认保存后 A 的值为 10，冲突辅助文件消失，仓库仍为 r10 且值为 12。
7. 重新打开 A，预览 Logic.cs，以 Shift+F10 调出文件菜单，选择还原。第一轮取消复核，第二轮在最终确认按 Return，默认焦点为取消。逐次读取文件确认内容未变。第三轮明确确认，文件恢复为 12，余下三项改动、未关联文件字节和工作目录内文件清单不变。用 `svnadmin verify` 检查 r0–r10。
8. 使用独立的本机 Apache 与 mod_dav_svn。凭据由匿名管道传递，保存选项默认关闭，检查安全输入框、进程输出和独立用户目录。成功检出 r1 的 `测试.txt` 和 `Player.cs` 后，另起英文高倍缩放窗口访问过期证书端点。显示证书错误、保留检查入口、清空密码，取消后不登记副本。

### 自动化边界

在面板打开后设置 `directoryURL`，系统可能短暂返回旧的选中项。测试程序只在三个指定的选目录操作中预置起始目录，等到目录和唯一选中 URL 都与自建路径完全一致，才用 `stopModalWithCode:` 模拟确认响应。真实的 rfd 返回路径、检出和副本登记都经过应用代码。直接向面板发送 `ok:` 时，本机 AppKit 进入服务失败提示，自动化超时。系统面板按钮的人工点击仍需实机确认。取消用例直接调用系统面板的取消动作。

键盘测试在本进程内模拟窗口获得焦点的通知，向测试视图发送键盘事件，不抢占桌面输入。中文预编辑另通过 NSTextInputClient 验证。没有设置系统输入源、申请全局辅助功能权限或启用 VoiceOver。真实拼音选词、VoiceOver 朗读、默认钥匙串授权弹窗和 macOS 13 干净系统仍待验收。

## 本机复跑

在有图形会话的 Apple Silicon Mac 上，先按[开发手册](development.md)准备 Cargo 和 SVN 构建工具，确保 PATH 里有同版本的 svnadmin 和 svnlook，完整应用位于 `dist/VSCTree.app`。以下命令只使用新建的临时目录。

```sh
bash tools/appkit-lab.sh
```

如需包含 HTTPS 窗口，在已有[私有 DAV 环境](https.md)时设置 `VSCTREE_DAV_SERVER` 和 `VSCTREE_DAV_SVN_BIN`。也可以在已准备好打包工具的环境中使用下列命令。服务端需要 Apache 构建依赖和已校验的源码缓存。

```sh
(
  set -eu
  lab="$(mktemp -d)"
  trap 'rm -rf -- "$lab"' EXIT
  export VSCTREE_DAV_SVN_BIN="$(dirname "$(command -v svn)")"
  export SVN_DOWNLOADS="${SVN_DOWNLOADS:-$VSCTREE_DAV_SVN_BIN/../../downloads}"
  mkdir "$lab/dav"
  bash tools/https/build-server.sh "$lab/dav"
  export VSCTREE_DAV_SERVER="$lab/dav/server"
  bash tools/appkit-lab.sh
)
```

## 安装验证

[安装脚本](../tools/installed-macos.sh)只依赖系统命令、带校验和的 DMG 和可信的 r7 仓库快照。它检查临时安装副本，先卸载映像，再以独立用户目录和空 PATH 运行。脚本会在自己的仓库副本上移走钩子目录，执行双副本检出、提交和更新。默认模式验证本地预览包。可在发行验收时加 `--release`，额外检查映像、主程序和两个助手的 Developer ID 团队、时间戳、可执行文件加固运行时及 Gatekeeper 结果。

```sh
(
  set -eu
  lab="$(mktemp -d)"
  trap 'rm -rf -- "$lab"' EXIT
  svnadmin hotcopy local-svn/repository "$lab/snapshot"
  bash tools/installed-macos.sh dist/0.1.7/VSCTree-0.1.7-macOS-arm64.dmg "$lab/snapshot"
)
```

0.1.7 的临时签名包通过默认模式。正式模式在映像团队检查时按预期拒绝，后续 Developer ID 和 Gatekeeper 正向检查尚未执行。公证和装订票据验证仍由[正式打包流程](release.md)执行。本次未申请公证，未上传包。
