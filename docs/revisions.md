# 工作副本版本与更新结果

[项目入口](../README.md) · [技术设计](architecture.md) · [验收记录](verification.md) · [实测输出](verification-0.1.5.txt)

## 只提交一个文件后，为什么会同时看到 r7 和 r8

从新建的[本地样例](local-lab.md)开始，工作副本 A 的文件处于 r7。仅提交 `src/Logic.cs` 后，仓库生成 r8。其余文件仍在原来的版本，工作副本中留下四项待处理内容。此时可以继续工作，也可以在需要同步时点击“更新”。

![仅提交 Logic.cs 后，Player.cs 的 BASE 为 r7，底部显示混合版本 r7–r8](assets/mixed-revisions.png)

| 位置 | 表示的内容 |
| --- | --- |
| 右侧预览的 BASE r7 | 选中路径 Player.cs 用来比较的原件版本。预览保留了中文注释、UTF-16 编码、CRLF 换行和二进制 MIME 属性 |
| 状态栏的混合版本 r7–r8 | 当前副本各受控路径的最低与最高 BASE 版本。本地新增项没有 BASE，不会引入虚假的 r0。范围不表示中间每个版本都有文件 |
| 提交后的“已提交到 r8” | 此次提交的已核实版本。若服务端断线导致结果未知，需另行核对历史，不能依据本地范围重提 |
| 历史的第一条记录 | 从 HEAD 查询当前路径可见的最新变更，可能早于仓库全局最新修订 |
| SVN 1.15.0 | 随应用提供的 SVN 客户端版本。紧凑布局下悬停副本版本可查看根目录版本和客户端版本 |

## 复现与回归

在全新的 file 仓库中导入 first.cs 与 second.cs。只修改并提交 first.cs 后，根目录和 second.cs 仍在 r1，first.cs 在 r2。此时常规状态列表为空。旧版窗口缺少副本版本，单看改动列表或根目录都无法判断这个范围。再将带空格和中文的文件加入版本控制，svnversion 输出 `1:2M`，范围不变。

0.1.5 将 svnversion 与 svn 一起打包。[引擎](../crates/svn/src/revisions.rs)仅在本地读取版本，无需登录。状态栏独立列出切换路径和稀疏检出。工作副本不完整、存在管理锁、版本工具缺失或输出无效时，显示“副本版本未知”。修复原因后点击“刷新”。状态查询失败时仍展示错误。其他客户端在扫描过程中改动副本时，应再次刷新。

| 场景 | 核验结果 |
| --- | --- |
| 中文、英文和缩放 | 从子目录打开，选择性提交，刷新、重新打开后仍显示混合版本。更新后显示 r2，未选文件字节保留。880 × 560、200% 时通知和范围互不遮挡 |
| 冲突 | 来自第二份副本的同行修改进入本地后，更新结果含 r2 和 1 个未解决冲突。未复核前保持冲突 |
| 离线与传输中断 | 断线时本地版本查询仍能工作。服务端已写 r3 而未能送达回执时，本地仍为 r1–r2。中途断开的未完成目录不显示版本。见[HTTPS 记录](https.md) |
| 缺少配套工具 | 开发构建指定仅含 svn 的独立目录，PATH 仍可找到 svnversion。副本版本显示未知，四项改动仍可见。应用包使用自己的辅助程序，读到 r7–r8 |
| 独立安装 | 应用从只读 DMG 复制到有中文和空格的临时路径，卸载后运行。空 PATH 下检出两份格式 31 副本，只提交 notes.txt。A 仍有一份修改并显示混合 r7–r8，B 更新到 r8 且干净 |
| 十万路径 | 每轮核对本地 r0–r1，提交 4999 项后核对 r0–r2。这里的 r0 来自最初检出的空库根目录。详见[性能实测](performance.md) |

![英文界面最小窗口与 200% 缩放下的混合版本](assets/mixed-compact.png)

两张截图来自独立启用 ui-smoke 的开发构建，读取测试窗口自身的帧缓冲区。应用分发包未启用此特性。

## 本地复测命令

在项目根目录使用[开发手册](development.md)中的工具链。以下测试只向独立的临时副本写入。安装脚本需可信的 r7 样例仓库快照，脚本在临时目录另行复制并移除钩子。若本地样例已经提交过，先用 [local_lab](../crates/svn/examples/local_lab.rs) 在新目录重建样例。

```sh
export VSCTREE_TEST_SVN="$PWD/dist/VSCTree.app/Contents/Helpers/svn"
cargo test --locked --offline --workspace -- \
  parses_only_svnversion clean_mixed_and_switched missing_revision_tool \
  mixed_revisions_survive drop_filter_and_selective_commit update_and_review_real_conflict
lab="$(mktemp -d)"
svnadmin hotcopy local-svn/repository "$lab/sample"
svnadmin verify --quiet "$lab/sample"
bash tools/installed-macos.sh dist/0.1.5/VSCTree-0.1.5-macOS-arm64.dmg "$lab/sample"
```

本轮在 macOS 27.3.1、Apple Silicon 完成。最低系统、正式签名公证、系统凭据交互、真实输入法和读屏仍按[计划](development-plan.md)单独验收。
