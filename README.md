# VSCTree

VSCTree 是用 Rust 和 egui 编写的独立 Git 与 SVN 桌面客户端。打开工作副本后，左侧切换项目，中间勾选要提交的文件，右侧查看代码差异。点击文件只会预览。支持简体中文和英文。

**macOS 0.2.0 开发版** 新增[Git 工作台](docs/git.md)，支持新建、克隆、暂存、选择性提交、历史、本地分支、快进拉取、推送和冲突处理。使用本机 Git，继续内置 Apache Subversion 1.15.0。还原需二次确认，执行后没有应用备份。

## 本机试用

- 双击[打开本地 Git 样例](tools/open-local-git.command)。两个克隆指向本机裸库。初始 A 有五项改动，B 干净。可直接比较 UTF-16 的 Player.cs 和部分暂存的 Logic.cs。见[操作与复现](docs/git.md)。
- 双击[打开本地 SVN 样例](tools/open-local-svn.command)。样例从 r7 开始，保留已有操作结果。见[复现命令与逐版验收](docs/local-lab.md)。

两种样例都使用真实仓库与独立设置。应用不会自动推送 Git 提交。

![Git 工作台和 C# 左右差异](docs/assets/git-0.2.0.png)

## 直接使用

| 目标 | 本次生成的本地产物 | 验证范围 |
| --- | --- | --- |
| macOS 13+，Apple Silicon | [VSCTree.app](dist/VSCTree.app) · [DMG](dist/VSCTree-0.2.0-macOS-arm64.dmg) | macOS 27.3.1 原生构建与窗口实测。仅本机临时签名，未公证 |
| Windows x64，0.1.9 仅 SVN | [便携 ZIP](dist/windows/VSCTree-0.1.9-Windows-x64.zip) | Windows 程序经 Wine 实测，未签名。文件名受系统代码页限制 |
| Linux x86_64，0.1.9 仅 SVN | [便携 tar.gz](dist/linux/VSCTree-0.1.9-Linux-x86_64.tar.gz) | Linux 程序经 Blink 实测，需图形会话与 OpenGL |

macOS 可在本机打开应用，或打开 DMG 后拖到“应用程序”。其他机器可能因 Gatekeeper 拒绝未公证的应用。Windows 和 Linux 需完整解压，保留内置 SVN、证书、标记文件和许可目录。安装与验证见[发布说明](docs/release.md)，归档校验和见[本次验收记录](docs/verification.md)。从源码获取项目时，构建产物由打包脚本生成。

## SVN 日常操作

![macOS 上运行的 VSCTree，展示本地仓库 A 的五项改动和 Player.cs 左右差异](docs/assets/csharp-0.1.9.png)

1. 打开已有工作副本，或检出可信的 `https://`、`file://` 地址到空目录。可将副本子目录拖入窗口，应用会定位实际根目录。HTTPS 密码默认只用于当前会话。手动保存后可用相同的账号与仓库地址[读取或删除密码](docs/https.md)。
2. 选中文件查看左右对照，也可切换统一差异或属性差异。过滤不会清掉已勾选文件。打开[文件树](docs/assets/tree-0.1.9.png)，点目录旁的箭头展开或收起，也可用 → 和 ←。双击目录进入该层，右键菜单支持添加、移动和计划删除。
3. 勾选路径，填写提交说明，点击“复核路径”。检查新增父目录、移动两端、删除子树和剩余改动，再确认提交。提交结果不明时先核对历史，应用会拦住重复写入。
4. “刷新”检查本地状态和版本范围。“更新”从仓库同步，显示复扫得到的版本和待解决冲突。文本冲突可以逐块选择或手工编辑，保存并标记解决后仍需单独提交。
5. 切换语言、调整缩放和配置外部合并工具都在“设置”中。外部合并可选用自行安装的 KDiff3。只有确认保存并标记解决才会改动工作副本。
6. ⌘O 打开，⌘R 刷新，⌘F 过滤，方向键浏览，空格只切换当前可见焦点行的勾选，Shift+F10 打开文件菜单，⌘Return 打开提交窗口。Windows 和 Linux 用 Ctrl 替代 ⌘。

只想熟悉流程时，可双击[离线中文原型](prototype.html)。原型仅操作内存里的示例数据，页面刷新即可重置。

## 开发与交付

| 从哪里开始 | 文档 |
| --- | --- |
| 理解用户场景与范围 | [产品与交互](docs/product.md) · [离线原型](prototype.html) |
| 构建、运行和调试 | [技术开发手册](docs/development.md) · [Rust 架构与仓库规则](docs/architecture.md) |
| 管理任务与验收 | [并行开发计划](docs/development-plan.md) · [A01–A19 验收标准](docs/acceptance.md) · [实测记录](docs/verification.md) |
| 复测关键行为 | [窗口交互](docs/ui-testing.md) · [HTTPS 与断回执](docs/https.md) · [十万路径性能](docs/performance.md) |
| 构建分发包 | [平台与许可说明](docs/release.md) · [Windows 构建与路径限制](docs/windows.md) · [三平台 CI](.github/workflows/desktop.yml) |

正式首发目标仍是 Apple Silicon。最低系统实机、签名公证、默认钥匙串授权弹窗、读屏与输入法，以及 Windows 和 Linux 的原生桌面验收尚待完成。发起分支合并、远程仓库浏览和 Finder 等文件管理器扩展留在后续版本。
