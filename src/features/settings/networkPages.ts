import type { NetworkPrefs } from "@/types/session";

export const titles = {
  network: "网络与连接",
  addresses: "定向地址",
  advanced: "高级设置",
  logs: "网络诊断",
};
export type NetworkPage = keyof typeof titles;
export type NetworkControls = {
  disabled: boolean;
  save: (patch: Partial<NetworkPrefs>, message?: string) => Promise<boolean>;
};
export const protocols = [
  {
    label: "兼容模式",
    description: "可连接 uTalk、内网通和飞鸽。",
    nativeOnly: false,
    nwt: true,
  },
  {
    label: "仅内网通",
    description:
      "使用内网通原生协议，消息未加密。停用飞鸽互通、uTalk 加密聊天和 uTalk 群。",
    nativeOnly: true,
    nwt: true,
  },
  {
    label: "关闭内网通",
    description: "停用内网通原生协议，保留 uTalk 和飞鸽互通。",
    nativeOnly: false,
    nwt: false,
  },
];
