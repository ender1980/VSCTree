# 在 VSCTree 中使用 Git

[项目入口](../README.md) · [技术设计](architecture.md) · [开发手册](development.md) · [实测结果](verification.md)

macOS 0.2.0 开发版可直接打开 Git 工作树或 SVN 工作副本。Git 使用本机命令行程序，本次在 Apple Silicon 上用 Apple Git 2.54.0 验证。建议使用较新的 Git 2.x 版本。macOS 可安装 Xcode Command Line Tools 或 Homebrew Git。可以将环境变量 VSCTREE_GIT 设为可执行文件的绝对路径。内置的 SVN 独立工作。

## 用本机样例试一次

双击[打开 Git 样例](../tools/open-local-git.command)。脚本使用项目里的 macOS 应用和独立的 local-git/settings 目录，不会替换平时的最近项目。A、B 都指向本机的 local-git/origin.git 裸库。请打开 A 或 B。提交、还原、推送会真实修改样例。脚本不会重置已经做过的操作。

![Git 工作台中显示 Player.cs 的 UTF-16 源码差异](assets/git-0.2.0.png)

创建时 main 上有三次提交。A 另有一个本地分支 feature/movement，B 干净。下面是 A 的初始状态。

| 文件 | 初始状态 | 适合试用的操作 |
| --- | --- | --- |
| Player.cs | 未暂存，UTF-16LE、CRLF | 在左右和统一差异中查看 Speed 从 6 变成 9 |
| data.bin | 未暂存，二进制 | 检查文件大小和类型 |
| notes.md | 已暂存 | 查看从 notes.txt 重命名的历史，保留暂存内容 |
| src/Logic.cs | 部分暂存 | 切换全部改动、已暂存差异和未暂存差异，分别比较 8 与 12、8 与 10、10 与 12 |
| 草稿.txt | 未跟踪 | 暂存后可勾选，取消暂存保留磁盘文件 |

要验证选择性提交，只勾选 Player.cs，填写说明并复核。提交后 A 留下四项改动，notes.md 和 src/Logic.cs 的暂存内容保持不变。此时 B 和裸库仍停在原提交。通过“Git 操作 → 推送当前分支”核对地址与提交，再在 B 执行“获取远端”和“拉取（仅快进）”。B 应只收到 Player.cs 的更改。

## 日常工作

- 从“打开工作副本”选择目录，或拖入子目录。应用会找到最近的工作树根，支持带 .git 文件的关联工作树。可从左上角 VSCTree 菜单新建仓库或克隆。目标必须是现有父目录下的新路径或空目录，且位于其他副本之外。新仓库默认分支为 main。
- 本地克隆可选绝对路径或 file:// 地址。HTTPS 使用 Git 配置的凭据助手和信任设置，禁止在地址中写账号、密码、查询串或片段。不会弹出终端询问密码。只打开可信仓库，Git 配置中的钩子、过滤器及凭据助手可能运行本机程序。
- “Git 操作 → 提交身份”可以明确设置当前仓库的姓名、邮箱。修改会影响共享仓库配置的关联工作树，其他仓库与全局配置不变。已有 Git 身份可直接使用。
- 文件列表单击只预览。右键或详情栏可以暂存或取消暂存。未跟踪文件要先暂存。部分暂存的文件要先核对两份内容，再决定是用工作区内容替换暂存版本，还是取消暂存。两者均会改变原暂存内容，应用不提供逐行暂存。
- [提交窗口](assets/git-commit-0.2.0.png)只提交勾选文件的完整内容，其他已暂存文件留在暂存区。移动两端会列入复核。提交写入本地仓库，推送要另行确认。[提交历史](assets/git-history-0.2.0.png)支持按哈希、作者或说明搜索，点击变更路径查看和第一父提交的差异。
- 在文件树右键移动或计划删除干净的受控文件。还原需要两次确认，会将所选文件的工作区和暂存区恢复到 HEAD，不保留备份。新增文件还原只取消暂存。重命名需要先取消暂存，再分别处理两端。
- 在“管理分支”中创建或切换本地分支。切换和拉取前请先处理本地改动，包括未跟踪文件。拉取只允许快进。同步使用已有的 origin，拉取和推送面向当前同名分支。上游不匹配、多个目标地址、含凭据地址或不支持的协议会阻止相应操作。新建仓库需要先在 Git 中添加 origin。首次推送新分支不会自动设置上游。
- 已有合并冲突可查看共同基线、本地与传入内容。普通 Git 标记未附基线片段时，基线栏展示全文。选择冲突块或直接编辑结果，复核后确认保存，结果会暂存。二进制冲突可选取完整一侧。合并提交要求明确勾选全部已暂存路径。无文件差异的合并、复杂树冲突、变基、拣选和其他进行中的多步操作，请在外部 Git 中完成后刷新。

## 本版边界

仅支持本地和 HTTPS 传输。未提供 SSH、强推、主动发起分支合并、贮藏管理、标签管理、子模块写入及裸库浏览。预览比较 Git 对象与本地字节，换行转换和自定义过滤器可能使显示内容与 Git 命令行的补丁不同。C# 差异支持 UTF-8、UTF-16 和 GBK 回退。内置逐块合并编辑限 UTF-8 文本，其他编码按整文件复核。含控制字符或非 UTF-8 的路径不在本版支持范围内。已验证的 HTTPS 场景使用本机临时证书，未连接外部托管服务。

## 复现

[Git 十万文件专项](performance.md)单独运行，使用临时目录。

在项目根目录执行。需 Cargo 和本机 Git。另建目录，样例程序遇到已存在的目录会退出。源码方式启动桌面程序还需按[开发手册](development.md)准备 SVN 1.15 及配套工具。

~~~sh
lab="$(mktemp -d)"
cargo run --locked --offline -p vsctree-svn --example git_lab -- "$lab/demo"
git -C "$lab/demo/origin.git" fsck --full
git -C "$lab/demo/A" -c core.quotePath=false status --short --branch
git -C "$lab/demo/B" status --short --branch
app="dist/VSCTree.app/Contents/MacOS/vsctree"
VSCTREE_HOME="$lab/settings" "$app" --status "$lab/demo/A/src"
VSCTREE_HOME="$lab/settings" "$app" "$lab/demo/A"
~~~

本机常驻样例已创建。可用下列命令直接打开 B 或重跑独立测试。HTTPS 脚本需 Python 3、OpenSSL 和 Git 的 http-backend，只监听 127.0.0.1 随机端口，临时主目录与证书随脚本退出清理。

~~~sh
tools/open-local-git.command B
cargo test --locked --offline -p vsctree-svn --test real_git
cargo test --locked --offline -p vsctree ui_tests::git
python3 -IB tools/git-https-lab.py
~~~
