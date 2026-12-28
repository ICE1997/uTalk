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
    description: "连接 uTalk、内网通和飞鸽",
    nativeOnly: false,
    nwt: true,
  },
  {
    label: "仅内网通",
    description: "消息不加密，停用飞鸽和 uTalk 加密聊天、群",
    nativeOnly: true,
    nwt: true,
  },
  {
    label: "关闭内网通",
    description: "仅 uTalk 和飞鸽",
    nativeOnly: false,
    nwt: false,
  },
];
