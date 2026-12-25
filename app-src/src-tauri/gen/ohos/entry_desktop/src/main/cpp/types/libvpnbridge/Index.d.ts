/**
 * VPN TUN fd 跨进程中继（SCM_RIGHTS）。
 * sendFd: connect unix socket -> sendmsg 'F' + SCM_RIGHTS(fd) -> 等 'A' ack -> close。
 * sendBye: 发送 'B'（VPN 断开通知）。
 * 返回 0 = 成功；负数 = -errno（connect 失败如 -ENOENT 由调用方换候选路径重试）。
 */
export const sendFd: (path: string, fd: number) => number;
export const sendBye: (path: string) => number;
