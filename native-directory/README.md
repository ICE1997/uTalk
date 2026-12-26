# 内网通名片服务

独立进程，使用 JSON Lines 从标准输入接收本机配置、已发现的 IP 和设备标识，标准输出仅返回就绪状态和匹配的公开姓名、部门。绑定 UDP 9012，只有来自允许地址的 UDP 9011 公告才能触发名片交换。退出、停用发现或重启网络服务会断开。没有聊天、文件、账户、日志或数据库接口。

- Windows x64 构建时用 Python 3.10+ 执行 `python -I -B native-directory/prepare.py .local/nwt-runtime`。首次构建下载固定版本并核对 SHA-256。开发时可将目的目录换为 `target/debug/native-directory`。
- 本机回环测试用 `.local/nwt-runtime/python.exe -I -B .local/nwt-runtime/test_directory.py`，需要回环地址 UDP 9012 空闲。
- 使用时将整个 native-directory 目录放在 uTalk.exe 旁。单独运行时第一行提供 bind、uid、instance、name、department，后续每行提供 ip、uid、subnet 或 reset=true。关闭输入即退出。

## 来源与许可

此目录中的名片服务以 GPL-3.0-only 提供，随包附完整 Python 源码和 LICENSE。使用 [skyjt/teahouse](https://github.com/skyjt/teahouse/tree/85ce282dc8f447b45624cb8cab7b0305396e90f0/native/nwt) 的 wire_codec.py，原样随附，保留上游许可证。打包脚本 prepare.py 列出了依赖来源、版本和校验值。

嵌入版 [CPython 3.12.10](https://www.python.org/downloads/release/python-31210/) 见 LICENSE.txt，[PyENet 1.3.17](https://pypi.org/project/pyenet/1.3.17/) 见 PyENet-LICENSE，[ENet](https://github.com/lsalzman/enet/tree/v1.3.17) 见 ENet-LICENSE。
