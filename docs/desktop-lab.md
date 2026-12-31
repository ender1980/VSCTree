# VSCTree 0.1.3 原生窗口与故障恢复验证

[本地 SVN 样例](local-lab.md) · [验收矩阵](verification.md) · [测试清单](verification-0.1.3.txt) · [大库性能](performance.md)

2026 年 12 月 30 日在 macOS 27.3.1、Apple M6、24 GiB 内存上实测。正常工作台使用 APFS，容量不足场景单独挂载临时 HFS+ 映像。所有写入、断线、进程退出都在本次创建的私有仓库和工作副本中执行。项目内的长期样例仅复核版本及状态。

## 发现及修复

| 复现步骤 | 原先问题 | 修复及核验 |
| --- | --- | --- |
| 更新时写满测试卷 | SVN E000028 与 SQLite S13 被归为通用失败，恢复标记被清除 | 显示空间不足并保留恢复标记。释放空间后核对，管理锁仍在时禁止解除保护。独立清锁、核对、更新后 8 MiB 内容与原件一致，本地编辑保留 |
| HTTPS 传输中断 | 检出过程中出现 E000054，通用错误无法表明断线原因。另一轮在更新中出现 E120106 | 连接重置及截断按网络故障处理。复测一次检出落盘 3/128、更新落盘 1/128。原端口恢复后两份副本都补齐，全部文件逐字节一致。[网络测试](https.md) |
| 过滤后焦点被隐藏，再按空格 | 第一条可见文件被意外选中 | 未定位可见焦点前不改变选择。方向键可重新定位，空格随后只勾选焦点文件 |
| 刷新时滚动 5000 行列表 | 整个列表禁用，滚轮无响应 | 只禁用过期快照中的行操作。实机验证过滤、滚动在扫描完成前生效，旧快照仍不能写入 |
| 比较空文件和长路径 | 删除空文件时显示“文件内容未变化”。同前缀路径丢失末尾 | 单独显示新增、删除和未纳管，保留文件名后缀，增设完整路径入口。历史二进制元数据回归核对了 3 字节到 4 字节的变更 |
| 查看超长代码行 | 单行排版可能覆盖整个 2 MiB 预览预算 | 原始行对齐后再拆段，保持行号、变更计数与复制内容。用连续 10 万个汉字及另一边的制表符验证分段、跳转索引和下一行对齐 |

![在原生工作台区分两个同前缀的 C# 文件](assets/long-path.png)

[提交选择截图](assets/long-path-commit.png) · [删除零字节文件截图](assets/empty-file.png)。截图由启用 ui-smoke 的客户端读取自身画面。分发包没有启用该功能。

## 更新时关闭整个测试进程组

1. 为本机原生窗口准备自己的 URL、工作副本与配置。先提交 Local.cs，再修改但不提交。随后由独立 SVN 导入 1200 个文件。
2. 窗口发起真实更新。观察到文件落盘后，测试脚本终止自己创建的独立进程组，包括窗口和其 SVN 子进程。最后一轮记录到 3/1200，配置仍有一条内容为 update 的恢复标记。
3. 首次重启确认恢复标记仍在，普通写入被拒。退出后只在该测试副本中确认并处理残留 SVN 管理锁。再次启动，显式核对后更新。1200 个文件逐个与输入比对，Local.cs 保留修改，SVN 状态只剩这一项。

真实项目发生中断时，先确认其他客户端的活动和仓库历史，再按需要处理锁。不要手工删除 .svn 或恢复记录。处理管理锁不会自动补齐未完成的目录。重新打开并核对，使用“更新”将工作副本同步到 HEAD。提交结果不确定时先查历史，避免重复提交。

## 复现命令

在图形桌面会话中从根目录运行。需要 SVN 1.15 的 svnadmin 与 svnlook 位于 PATH 中，或设置对应的 VSCTREE_TEST_SVNADMIN 与 VSCTREE_TEST_SVNLOOK。脚本仅对自己新建的临时目录执行操作，退出后清理。磁盘测试只写入固定容量的独立映像。窗口测试会依次打开和关闭应用窗口。

```sh
export VSCTREE_TEST_SVN="$PWD/dist/VSCTree.app/Contents/Helpers/svn"
cargo test --locked --release -p vsctree --bin vsctree -- disk_full --ignored --nocapture
cargo test --locked -p vsctree --bin vsctree -- keyboard_only_commit external_diff3 scrolling_during_refresh
cargo build --locked --release -p vsctree --features ui-smoke --target-dir target/render-check
python3 -B tools/desktop-lab.py target/render-check/release/vsctree interrupt
python3 -B tools/desktop-lab.py target/render-check/release/vsctree measure --runs 20
```

[驱动脚本](../tools/desktop-lab.py)限定测试进程组并检查已落盘的状态与内容。[窗口探针](../src/smoke.rs)只编入显式启用 ui-smoke 的构建，执行测试操作前要求匹配测试目录、专用标志、工作副本和本地 URL。普通发行构建不可使用 ui-smoke。外部合并另用 macOS 自带的 diff3 测试私有输入和冲突保护，未安装第三方图形合并程序。
