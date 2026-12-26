# 内网通原生名片和文字服务

独立进程，使用 JSON Lines 和 uTalk 通过本地管道交换名片、文字和送达回执。绑定 UDP 9012，仅对配置允许且已由 UDP 9011 发现的地址建立会话。设备标识匹配、名片及就绪通知到齐且对方声明 MSG 能力后才能收发原生文字。退出、停用发现或重启网络服务会断开。服务不记录日志或操作数据库，聊天记录由 uTalk 管理。

- Windows x64 构建时用 Python 3.10+ 执行 `python -I -B native-directory/prepare.py .local/nwt-runtime`。首次构建下载固定版本并核对 SHA-256。开发时可将目的目录换为 `target/debug/native-directory`。
- 本机回环测试用 `.local/nwt-runtime/python.exe -I -B .local/nwt-runtime/test_directory.py`，需要回环地址 UDP 9012 空闲。
- 使用时将整个 native-directory 目录放在 uTalk.exe 旁。单独运行时第一行提供 bind、uid、instance、name、department，后续每行提供 ip、uid、subnet 或 reset=true。原生文字请求使用 ip、uid、message（数字编号）和 text，回执使用 ip、uid 和 ack。服务返回对应消息、回执、failed（提交失败）、lost（连接失效）或 quit（对端退出）。关闭输入即退出。

## 来源与许可

此目录中的原生服务以 GPL-3.0-only 提供，随包附完整 Python 源码和 LICENSE。使用 [skyjt/teahouse](https://github.com/skyjt/teahouse/tree/85ce282dc8f447b45624cb8cab7b0305396e90f0/native/nwt) 的 wire_codec.py，原样随附，保留上游许可证。打包脚本 prepare.py 列出了依赖来源、版本和校验值。

嵌入版 [CPython 3.12.10](https://www.python.org/downloads/release/python-31210/) 见 LICENSE.txt，[PyENet 1.3.17](https://pypi.org/project/pyenet/1.3.17/) 见 PyENet-LICENSE，[ENet](https://github.com/lsalzman/enet/tree/v1.3.17) 见 ENet-LICENSE。
