// [鸿蒙化] Phase 3: VPN TUN fd 跨进程中继（Extension -> 主进程 Rust）
// napi 模块 "vpnbridge"（产物 libvpnbridge.so），供 VpnExtAbility.ets 调用：
//   sendFd(path, fd) -> number  connect unix socket, sendmsg 'F' + SCM_RIGHTS(fd), 等 'A' ack
//   sendBye(path)    -> number  sendmsg 'B'（无 cmsg，通知主进程 VPN 断开）
// 返回值：0 = 成功；负数 = -errno（connect 失败 -ENOENT/-ECONNREFUSED 由 ArkTS 侧换候选路径重试）。
// cmsg 写法参考 POSIX SCM_RIGHTS 通行实现（真机已验证可用）。

#include "napi/native_api.h"

#include <errno.h>
#include <stdint.h>
#include <string.h>
#include <unistd.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/un.h>

#define VPNBRIDGE_PATH_MAX 200
#define VPNBRIDGE_ACK_TIMEOUT_SEC 5

// connect -> sendmsg(1 byte [+ SCM_RIGHTS fd]) -> recv 1 byte ack 'A' -> close
// with_fd: 1 = 'F' 携带 fd；0 = 'B' 无 cmsg
static int bridge_send(const char *path, int fd, int with_fd)
{
    if (path == NULL || path[0] == '\0') {
        return -EINVAL;
    }
    if (with_fd && fd < 0) {
        return -EBADF;
    }

    int sock = socket(AF_UNIX, SOCK_STREAM, 0);
    if (sock < 0) {
        return -errno;
    }

    struct sockaddr_un addr;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    // sun_path 上限 108 字节（含 NUL）
    if (strlen(path) >= sizeof(addr.sun_path)) {
        close(sock);
        return -ENAMETOOLONG;
    }
    strncpy(addr.sun_path, path, sizeof(addr.sun_path) - 1);

    if (connect(sock, (struct sockaddr *)&addr, sizeof(addr)) < 0) {
        int e = errno;
        close(sock);
        return -(e != 0 ? e : ECONNREFUSED);
    }

    // ack 等待加超时，防止主进程 accept 后异常不回复导致 Extension 卡死
    struct timeval tv;
    memset(&tv, 0, sizeof(tv));
    tv.tv_sec = VPNBRIDGE_ACK_TIMEOUT_SEC;
    setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));

    char buf[1];
    buf[0] = with_fd ? 'F' : 'B';

    struct iovec iov;
    memset(&iov, 0, sizeof(iov));
    iov.iov_base = buf;
    iov.iov_len = 1;

    char cbuf[CMSG_SPACE(sizeof(int))];
    memset(cbuf, 0, sizeof(cbuf));

    struct msghdr msg;
    memset(&msg, 0, sizeof(msg));
    msg.msg_iov = &iov;
    msg.msg_iovlen = 1;
    if (with_fd) {
        msg.msg_control = cbuf;
        msg.msg_controllen = sizeof(cbuf);
        struct cmsghdr *cm = CMSG_FIRSTHDR(&msg);
        if (cm == NULL) {
            close(sock);
            return -ENOMEM;
        }
        cm->cmsg_level = SOL_SOCKET;
        cm->cmsg_type = SCM_RIGHTS;
        cm->cmsg_len = CMSG_LEN(sizeof(int));
        memcpy(CMSG_DATA(cm), &fd, sizeof(int));
    }

    ssize_t n = sendmsg(sock, &msg, 0);
    if (n != 1) {
        int e = errno;
        close(sock);
        return -(e != 0 ? e : EIO);
    }

    char ack = 0;
    ssize_t r = recv(sock, &ack, 1, 0);
    close(sock);
    if (r == 1 && ack == 'A') {
        return 0;
    }
    return -EIO; // 无 ack / ack 非 'A' / recv 超时
}

static napi_value make_result(napi_env env, int rc)
{
    napi_value result = NULL;
    if (napi_create_int32(env, (int32_t)rc, &result) != napi_ok) {
        return NULL;
    }
    return result;
}

static napi_value SendFd(napi_env env, napi_callback_info info)
{
    size_t argc = 2;
    napi_value args[2] = {NULL, NULL};
    napi_get_cb_info(env, info, &argc, args, NULL, NULL);

    char path[VPNBRIDGE_PATH_MAX];
    size_t plen = 0;
    int32_t fd = -1;
    if (argc < 2
        || napi_get_value_string_utf8(env, args[0], path, sizeof(path) - 1, &plen) != napi_ok
        || napi_get_value_int32(env, args[1], &fd) != napi_ok) {
        return make_result(env, -EINVAL);
    }
    path[plen] = '\0';

    return make_result(env, bridge_send(path, (int)fd, 1));
}

static napi_value SendBye(napi_env env, napi_callback_info info)
{
    size_t argc = 1;
    napi_value args[1] = {NULL};
    napi_get_cb_info(env, info, &argc, args, NULL, NULL);

    char path[VPNBRIDGE_PATH_MAX];
    size_t plen = 0;
    if (argc < 1
        || napi_get_value_string_utf8(env, args[0], path, sizeof(path) - 1, &plen) != napi_ok) {
        return make_result(env, -EINVAL);
    }
    path[plen] = '\0';

    return make_result(env, bridge_send(path, -1, 0));
}

static napi_value Init(napi_env env, napi_value exports)
{
    napi_property_descriptor desc[] = {
        { "sendFd", NULL, SendFd, NULL, NULL, NULL, napi_default, NULL },
        { "sendBye", NULL, SendBye, NULL, NULL, NULL, napi_default, NULL },
    };
    napi_define_properties(env, exports, sizeof(desc) / sizeof(desc[0]), desc);
    return exports;
}

static napi_module vpnbridgeModule = {
    .nm_version = 1,
    .nm_flags = 0,
    .nm_filename = NULL,
    .nm_register_func = Init,
    .nm_modname = "vpnbridge",
    .nm_priv = NULL,
    .reserved = { 0 },
};

__attribute__((constructor)) void RegisterVpnbridgeModule(void)
{
    napi_module_register(&vpnbridgeModule);
}
