# 隔离 HTTPS 集成验证

[开发手册](development.md) · [验收矩阵](acceptance.md) · [集成测试](../tests/https.rs)

0.1.9 使用包内客户端和隔离的本机 DAV 服务，重新通过适配层及 macOS 私有钥匙串测试。验证认证失败和取消后不保存、会话登录、明确授权写入、路径和账号隔离、锁定后回退、删除、明文检查。AppKit 另完成 HTTPS 检出和 200% 英文界面下的过期证书拒绝。见[本轮测试输出](verification-0.1.9.txt)。系统登录钥匙串和信任设置保持不变，真人系统授权弹窗待验。

0.1.8 使用新应用包内的 svn、svnversion 和证书集合，搭配隔离的 Apache 与 mod_dav_svn。适配层及独立钥匙串两项均通过。[AppKit 窗口](desktop-0.1.8.md)两轮完成 HTTPS 检出、过期证书拒绝和未授权保存检查。未使用登录钥匙串或修改系统信任。

## 实测结果

2026 年 12 月 30 日，在 Apple Silicon、macOS 27.3.1、Rust 1.101.0、Python 3.9.6 上完成。客户端为打包脚本编译的 Subversion 1.15.0，使用 ra_serf 和 Serf 1.3.10。0.1.6 复测使用的构建缓存为 `svn-darwin-arm64-956161e9d5cd0587`，已核对其中的 `SHA256SUMS`。服务端为单独编译的 Apache HTTP Server 2.4.72、mod_dav_svn 1.15.0 和 OpenSSL 3.6.5。

运行 `isolated_svn_https` 和重新编译服务端后再运行，均得到 `1 passed; 0 failed`。测试从 Rust 的 `vsctree_svn::Svn` 接口发起请求。另一次从最终 macOS 应用复制内置 svn 和 CA 集合到测试专用前缀，搭配同批 svnadmin、svnlook 重新编译隔离服务并验证，整项通过。0.1.2 新增过期证书场景，再次使用包内 CLI 和证书集合通过。

| 场景 | 观测结果 |
| --- | --- |
| 未信任证书 | 使用打包版 CA 集合访问临时 CA 签发的证书，返回 `Certificate` |
| 已过期证书 | 同一受信临时 CA 为正确的 127.0.0.1 签发测试叶证书，截止时间为 2020 年 1 月 2 日。独立读取 notAfter 确认已过期，检出返回 `Certificate`，私有配置目录为空 |
| 主机名错误 | 仅信任临时 CA，服务端出示同一 CA 为 other.invalid 签发的证书，访问 127.0.0.1 返回 `Certificate` |
| 登录和授权 | 未登录、错误用户名、正确用户名但密码错误均返回 `Authentication`。访问 Apache 禁止的路径返回 `Permission` |
| 凭据使用范围 | HTTPS 拒绝 URL 中的账号密码和带换行符的密码，返回 `Invalid`，报错不含密码。同一带换行符的密码不影响 `file://` 检出，核对两种方式取得的仓库 UUID 一致 |
| 本地仓库访问失败 | 在临时目录取消父目录的访问权限，`file://` 检出返回 `Permission`。恢复权限后，同一 URL 指向不存在的仓库，返回 `Io` |
| 检出和提交 | 使用临时账号检出 r1，核对仓库 UUID、URL 和 `测试.txt`。无凭据提交返回 `Authentication`，`svnlook youngest` 确认仍是 r1。登录后使用同一提交计划写入 r2，读取远程日志核对作者和说明，再用 `svnlook cat` 独立核对文件内容 |
| 工作副本版本 | 0.1.5 使用包内 svn 和 svnversion。选择性提交后本地为 r1–r2。第二份副本由 r1 更新至 r2。传输中断且目录未完成时版本未知。服务端落库 r3 并断开后，离线查询仍为 r1–r2。版本范围不能替代提交回执 |
| 历史版本和更新 | 将 r1 检出到第二个目录，读到原始内容。执行更新后无冲突，读到 r2 的内容 |
| 部分检出和更新 | 0.1.3 使用独立 transfer 库。128 份 64 KiB 文件部分完成后中止单进程 Apache，分别复现 E000054 连接重置和 E120106 响应截断。修复后归入 Network，已落盘的内容保留，副本显示未完成。恢复服务后显式更新，两份副本全部 128 项与服务端输入逐字节一致，更新前本地修改保留 |
| 提交回执丢失 | 服务端写入 r3 后、返回响应前断开连接。引擎返回 `UnknownOutcome`，工作副本里的文件仍为 r2、状态为 `Modified`。向已停用的端口检出返回 `Network` |
| 在途取消 | 另一个本机 TLS 服务完成认证质询，核对 OPTIONS 请求的 Basic 账号和随机密码后暂缓响应。此时私有配置只为 127.0.0.1 启用 Basic 和 Digest。触发取消后 3 秒内返回 `Cancelled` |
| 凭据残留 | 成功后再用无凭据客户端请求，仍返回 `Authentication`。检查若干失败操作之后及结束时的私有配置目录均为空，在途检查私有配置目录和收尾时检查整个临时测试目录，未发现随机密码明文 |

## 如何复核传输中断

独立传输库 r1 含两个文件，r2 加入 batch 目录。检出场景从空目录开始，更新场景先检出 r1 并修改 Player.cs。测试[服务](../tools/https/server.py)只观察目标目录，发现文件落盘便终止自己的临时服务进程。[测试](../tests/https.rs)要求中断时已下载 1 到 127 个文件，服务恢复前能读取未完成状态并确认不可按完整副本写入。测试通过私有管道请求在原端口重启，显式更新后逐个比对并确认无冲突。每次传输的断点可能不同。

## 如何确认提交已经生效

临时仓库的 `post-commit` 钩子只在 r3 写入后发出信号，并短暂等待。测试进程收到信号就终止它启动的单进程 Apache，让客户端收不到 DAV 的成功响应。如果提交在 15 秒内没有自行返回，测试会取消任务并判定失败。

测试直接在仓库目录运行 `svnlook youngest`、`author`、`log` 和 `cat`。实测最新版本为 r3，作者为 `fixture`，日志是 `Lost response`，`测试.txt` 内容为 `lost response` 加换行。此时工作副本仍显示本地修改。遇到 `UnknownOutcome` 时应先核对仓库历史和实际内容，再刷新工作副本，避免重复提交。

## 复现

在工作区根目录使用普通用户运行。需要 Rust、Xcode 命令行工具、Python 3、Bash、Perl、curl、unzip、shasum、openssl 和打包脚本所用的 GnuPG。首次构建会下载依赖。

```sh
cargo fetch --locked
bash tools/https/run.sh
```

已有打包脚本生成的客户端时，可复用其 `bin` 目录。该目录包含 svn、svnversion、svnadmin 和 svnlook，同级有 `ssl/cert.pem`。本轮验证使用此方式。可通过 `SVN_DOWNLOADS` 指向已有的源码包目录。脚本会核对归档的 SHA-256。

```sh
VSCTREE_DAV_SVN_BIN=/absolute/path/to/client/bin bash tools/https/run.sh
```

重复测试时可以保留私有服务端构建目录。以下命令只在当前会话内指定测试二进制和服务端。测试用例默认标记为 `#[ignore]`，常规工作区测试不会启动服务器。

```sh
export VSCTREE_DAV_SVN_BIN=/absolute/path/to/client/bin
build_dir="$(mktemp -d /tmp/vsctree-dav.XXXXXXXX)"
bash tools/https/build-server.sh "$build_dir"
export VSCTREE_DAV_SERVER="$build_dir/server"
cargo test --locked --offline -p vsctree --test https -- --ignored --exact isolated_svn_https
```

## 0.1.6 桌面认证与私有钥匙串

在 macOS 上运行 `bash tools/https/run.sh` 会顺序执行两个独立库的测试。第一项验证 SVN 适配层。第二项经[窗口测试](../src/ui_tests/keychain.rs)点击真实检出和账号表单，启动后台线程，连接带有短期证书的本机 Apache。测试用例 `ui_tests::keychain::private_keychain_checkout` 在 Debug 和 release 均通过。

**故障复现**　以 `https://127.0.0.1:端口/svn/` 检出并明确保存。另一窗口输入相同地址和账号时，两次都无法取回。仅将第二个窗口地址改为 `/svn` 即成功。写入按 `svn info` 返回的无尾斜线地址建立索引，查询与删除却用原始输入。现在三种操作共用解析后的地址，去掉尾斜线。大写 `HTTPS://` 可以显示凭据字段并成功登录。非默认端口、路径大小写和子路径仍参与区分。

| 情形 | 实际核对 |
| --- | --- |
| 错误密码 | 即使勾选保存，登录失败后重新显示检出窗口，清空密码和授权，系统未找到该条目 |
| 用户取消 | TLS 服务验证账号后暂缓响应。点击状态栏取消，3 秒内回到表单，清空密码和保存授权，没有创建条目 |
| 未勾选保存 | 正确密码检出成功，当前会话可用，钥匙串里没有该条目 |
| 明确保存 | 检出后核对 UUID、格式 31、保留原件和钥匙串原始字节。新窗口同地址读取后再次检出成功。其他账号或子路径读取失败 |
| 锁定 | 仅锁定测试文件，读取返回 OSStatus `-25293`。界面显示读取、删除和写入失败。取消保留原会话，再次应用可仅限会话，解锁后原值未变 |
| 删除和清理 | 解锁后明确删除，查询返回 `-25300`。应用会话清空密码。扫描服务端、测试钥匙串、各窗口配置和检出目录，未发现测试密码明文 |

**系统交互边界**　[共享测试服务](../tests/support/dav.rs)每次创建临时仓库与凭据。独立进程把 keyring 的测试后端指向用 Security.framework 新建的私有文件，使用与 macOS 后端相同的通用密码 API 和错误映射。进程禁止钥匙串交互，锁定命令只传该文件的绝对路径。没有使用个人登录钥匙串或修改搜索列表。默认域选择和真实授权弹窗仍应在专用测试账号验证。

## 0.1.4 窗口认证

[窗口回归](desktop-0.1.4.md)在独立测试进程模拟系统存储拒绝，核验切换用户名、读取失败后取消、写入失败后仅会话使用及单次授权。测试不读写用户默认钥匙串。真实认证服务与操作系统凭据库分别验收。

## 隔离范围

- [构建脚本](../tools/https/build-server.sh) 将 Apache、依赖库和 DAV 模块安装到临时前缀。[运行脚本](../tools/https/run.sh) 退出时清除它创建的服务端构建目录。打包器与 Cargo 的构建缓存保留。
- [测试服务](../tools/https/server.py) 只绑定 127.0.0.1 的临时端口。每轮新建仓库、一天有效的 CA、正常与异常服务器证书、账号、密码和工作副本。Apache 使用独立配置运行，最低 TLS 1.2，认证方式为 HTTPS 上的 Basic。
- 临时 CA 只放在客户端副本的证书目录中。全程验证证书链和主机名。测试不改系统信任、用户 SVN 配置、个人钥匙串或原始打包文件。临时密码通过管道交付，Apache 的临时账号文件只保存 bcrypt 哈希。
- 密码扫描覆盖取样时仍存在的文件。代理、企业证书部署、真实远端网络故障、默认钥匙串授权交互及 Windows 和 Linux 上的联网认证仍需分别验证。
