// 界面用例分成几个入口，node --test 会用多个进程并行运行它们。每个进程只启动
// 一个 Vite 服务和浏览器，按各文件的耗时分组。单独调试一个功能可执行
// node --test tests/ui/contacts.cases.mjs。
import "./ui/composer.cases.mjs";
import "./ui/appearance.cases.mjs";
import "./ui/native-groups.cases.mjs";
import "./ui/desktop.cases.mjs";
import "./ui/faces.cases.mjs";
import "./ui/shake.cases.mjs";
