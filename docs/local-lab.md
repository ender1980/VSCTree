# VSCTree 本地 SVN 验收

0.1.9 用[新版工作台](assets/csharp-0.1.9.png)复核保留二进制 MIME 的 Player.cs。另用 r7 的独立热拷贝检出两份副本，制造新增、删除、移动、缺失、未纳管、属性、内容和冲突。核对[真实状态图标](assets/status-0.1.9.png)和 SVN 原始输出，9 条主路径、1 项冲突，三份冲突辅助文件均未成为候选提交项。常驻库仍为 r7。

0.1.8 在新的临时库上两轮完成[原生工作台验收](desktop-0.1.8.md)。在常驻 A 打开文件树，展开 src 并选中 Logic.cs，可看到 limit 从 5 改为 8。勾选它后收起 src，顶部仍计 1 项，文件列表提示“已选隐藏 1”。展开后取消勾选即可。重新选择本地改动中的 Player.cs，可查看被误标为二进制的 UTF-16LE 源码。常驻库仍为 r7，A 有五项改动，B 干净。

0.1.7 在全新仓库复跑了以下 r1–r7 流程，[原生窗口回归](desktop-0.1.7.md)继续在独立临时库把 Player.cs 单独提交为 r8，再用键盘提交 notes.txt 为 r9，制造 r10 的三方冲突并验证合并与还原。常驻库保留在 r7。使用同版本的截图构建打开常驻 A，Player.cs 对照结果与下方基准图逐像素一致。另见[单文件提交后的版本范围](revisions.md)、[外部合并和原生控件回归](desktop-0.1.4.md)与[故障恢复报告](desktop-lab.md)。

[项目入口](../README.md) · [生成器](../crates/svn/examples/local_lab.rs) · [A01–A19 实测矩阵](verification.md) · [运行脚本](../tools/open-local-svn.command)

2026 年 12 月 30 日在 Apple Silicon、macOS 27.3.1 上验证。所有操作只接触新建的样例仓库与隔离的故障测试库。本地样例使用 `file://`，无需启动服务或输入账号。点击提交会真的产生版本，还原会丢弃所选改动，应用不会额外保存代码。

## 直接打开样例

在 Finder 中双击项目里的 `tools/open-local-svn.command`，或在项目根目录执行下方任一命令。脚本用已打包的客户端和 `local-svn/settings` 独立配置，默认打开 A。要在同一窗口切换，打开 A 之后将 B 文件夹拖入窗口。

```sh
tools/open-local-svn.command A
tools/open-local-svn.command B
```

| 位置 | 初始内容 |
| --- | --- |
| `local-svn/repository` | 真实 SVN 仓库，HEAD 为 r7。新检出地址为 `file:///Users/ender/Work/AI/VSCTree/local-svn/repository/trunk` |
| `local-svn/A` | 4 个已修改文件和 1 个未纳管文件，0 冲突。默认不勾选任何项 |
| `local-svn/B` | 与 A 同一个仓库、同一条 trunk，r7，0 改动、0 冲突 |

A 的首行 `Player.cs` 是带 BOM 的 UTF-16LE 和 CRLF。SVN 将其标为 `application/octet-stream`，VSCTree 显示中文注释和速度从 1 到 2 的变化。`src/Legacy.cs` 使用 GBK，`src/Logic.cs` 是 UTF-8，`data.bin` 保持二进制摘要，`scratch.cs` 需先显式添加。预览不会改写编码或 MIME 属性。

![使用真实副本 A 检查中文 C# 源码差异](assets/working-copy-r7.png)

图像来自启用 `ui-smoke` 的开发构建。正式打包命令未启用截图。另行启动 DMG 对应的应用，在独立 HOME 与空 PATH 下发现 1280 × 832 窗口，正常退出并回读 A 的路径及 1280 × 800 内容区尺寸。脚本入口也启动并正常退出。

## 生成与复现

只打开已有样例时，应用自带 SVN 即可。重新建库需要 Rust、svnadmin 和 svnlook 1.15，见[开发环境](development.md)。生成器通过应用的 Rust 适配层完成检出、变更与提交，另用 svnlook 和 svnadmin 核验。选择新目录，生成器拒绝覆盖已有目标，目标目录必须在现有工作副本之外。下方命令创建新的临时样例，保留现有的 `local-svn`。

```sh
export VSCTREE_TEST_SVN="$PWD/dist/VSCTree.app/Contents/Helpers/svn"
demo="$(mktemp -d)/sample"
cargo run --locked --offline -p vsctree-svn --example local_lab -- "$demo"
export VSCTREE_HOME="$demo/settings"
app="$PWD/dist/VSCTree.app/Contents/MacOS/vsctree"
"$app" --status "$demo/A"
"$app" --status "$demo/B"
svnadmin verify "$demo/repository"
svnlook changed -r 3 "$demo/repository"
svnlook changed --copy-info -r 6 "$demo/repository"
svnlook youngest "$demo/repository"
```

首次从干净源码树创建项目内样例时，将 `demo` 设为 `"$PWD/local-svn"`。生成器会输出本机 URL。工作副本记录绝对地址，移动项目后请在新路径另建样例或另行检出。重复指定现有目录时，已实测生成器直接退出且版本仍为 r7。

| 修订 | 操作与实际核对 |
| --- | --- |
| r1 | 新建 trunk，A 以格式 31 检出并保留原件 |
| r2 | 加入多种编码的 C#、二进制、带空格及 @ 的文件和两层目录。B 检出后核对仓库 UUID |
| r3 | A 同时改两项，只提交 notes.txt。svnlook 仅列出该路径，仓库 Logic.cs 仍为 1 |
| r4 | B 将 Logic.cs 的同一行改为 3 并先提交。A 的 2 被拒绝提交，更新后核对三方分别为 1、2、3。含标记的结果不能保存 |
| r5 | A 手工合并为 5。解决后核对仓库仍是 r4，随后单独提交才到 r5 |
| r6 | 仅选新名字 Controller.cs 进入复核，包含移动两端。svnlook 确认复制自 `trunk/src/Old name@1.cs:r5`，原路径已删除 |
| r7 | 删除 retired 目录前列出三条路径，先演练还原并核对文件字节，再删除并提交。A、B 更新后均干净，日志有七条。完整性校验覆盖 r0–r7，随后仅在 A 准备五项演示改动 |

## 故障复现与修复

以下用例均在独立目录中运行。故障注入不使用交付的 A、B。引擎测试见[真实 SVN 回归](../crates/svn/tests/real_svn.rs)，窗口与恢复见[控制器](../src/tests.rs)和[窗口交互](../src/ui_tests.rs)。

| 操作 | 修复后核验 |
| --- | --- |
| 浏览未纳管目录的下级目录和源码 | 遇到 W155010 时核对子目录所属的未纳管父项，允许只读预览。嵌套副本保持边界，不能跳过父项直接添加 |
| 查看空库、普通新增与未提交的重命名 | r0 不再查询不存在的 r1。普通新增返回空历史，移动项追溯原路径和修订。子目录中的移动两端均换算到副本根 |
| 修改从 r1 复制到 r3 的文件，期间源文件曾在 r2 修改 | 左侧标签显示 r1，实际对比原文与 r3 新内容。已验证界面同时出现正确的删除行和新增行 |
| 提交含残余冲突标记的 UTF-16 C# | 两种字节序及跨 64 KiB 读取边界均会拦截。源码字符串中的普通标记片段可通过，原字节不变 |
| 同一文件出现文本和属性冲突 | 同一种来源只显示一次。识别 SVN 生成的属性拒绝文件，已有同名用户文件仍显示且字节不变。无法判定时保持只读，拒绝自动解决。[实机效果](assets/combined-conflict.png) |
| 提交复核期间有外部改写，或临时配置目录不可写 | 仓库未增版，草稿和弹窗中显式选择仍保留。恢复权限并刷新后可复核 |
| 切到不含先前焦点的目录 | 清空旧路径的焦点与详情，不显示过期的文件操作 |
| 检出已落盘时取消并重启 | 副本保留，只读至用户核对。非空目的地不会被覆盖。空目录存在其他写入记录时不会将它当作检出重试 |
| 另一 SVN 客户端持有管理锁，或上次操作留下锁 | 已改文件可预览，提交和更新禁用，锁定目录不计为改动。持锁时不清除恢复标记。另测普通文件锁仍允许按原规则提交。[实机效果](assets/wc-locked.png) |
| 在 2,500 个新增文件的更新过程中强制中断 SVN 子进程 | 现场同时出现管理锁和未完成目录。外部清理后仍标记未完成，禁用提交和还原，通过更新补齐。自动化另用 320 个文件验证恢复到 r2、原有编辑不变。[实机效果](assets/interrupted-update.png) |
| 打开旧副本 | Subversion 源码内的 1.6.12 和 1.7 样例分别返回 E155036，格式 10、29。界面提示备份升级或另行检出。两份副本共 125 个文件逐个比较 SHA-256 均未变化 |
| 外部合并工具写入临时结果后以非零退出 | 磁盘原文、冲突状态和编辑器草稿保持原样 |
| HTTPS 证书过期、主机名不匹配或签发机构不受信 | 三种情况分别返回 Certificate。密码、权限、断线与回执丢失另见[隔离 HTTPS](https.md) |

常规 Unix 测试会让另一个真实客户端在临时仓库的 pre-commit 钩子中等待，随后拒绝该提交。还可通过 [DAV 构建脚本](../tools/https/build-server.sh)准备 Subversion 源码，在其构建目录运行 `make wc-lock-tester`，令 `VSCTREE_TEST_WC_LOCK` 指向 `subversion/tests/libsvn_wc/wc-lock-tester` 的绝对路径。测试会在自己的临时副本演练遗留锁与外部清理。应用不会自行执行 cleanup。

## 验收结论

0.1.2 的 Debug 与 release 各通过 79 项，含桌面程序 31 项、引擎单元 4 项、真实 SVN 集成 34 项、组件 10 项。单独通过 HTTPS 1 项和大型副本 2 项，合计 **82 项不同测试，0 失败**。格式与全目标严格 Clippy 通过。新增的 macOS CI 双副本步骤在本机运行通过，未触发远端流水线。

详见[压力测试](performance.md)、[窗口记录](ui-testing.md)、[安装包与待验项目](verification.md)。这台主机没有 Developer ID 证书。包使用 ad hoc 签名，尚未公证。干净 macOS 13、默认钥匙串授权交互、真实输入法与读屏、Windows 和 Linux 原生桌面仍需对应环境验证。
