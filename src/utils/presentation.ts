import type { ClientUpdate } from "../types/client";

export function errorText(value: unknown): string {
  const text =
    value instanceof Error
      ? value.message
      : typeof value === "string"
        ? value
        : "";
  return redact(text.trim()) || "操作未完成，请稍后重试。";
}

export function redact(text: string) {
  return (
    text
      // Quoted values may contain whitespace, commas and escaped quotes.
      // Truncated quotes are sensitive up to EOF. A bare assignment has no
      // reliable end marker, so mask the rest of that diagnostic line.
      .replace(
        /((?:password|token|private[_-]?key|invite(?:[_-]?code)?|secret)["']?\s*[=:]\s*)("(?:\\[\s\S]|[^"\\])*(?:"|\\?$)|'(?:\\[\s\S]|[^'\\])*(?:'|\\?$)|[^\r\n]*)/gi,
        (_match, key: string, value: string) => {
          const quote =
            value.startsWith('"') || value.startsWith("'") ? value[0] : "";
          return key + quote + "[已隐藏]" + quote;
        },
      )
      .replace(/Bearer\s+[^\s,"']+/gi, "Bearer [已隐藏]")
      .replace(/\b[0-9a-f]{64}\b/gi, "[已隐藏]")
  );
}

export function registrationNameError(name: string) {
  if (name === "." || name === "..") return "用户名不能仅为一个或两个点。";
  return /^[a-z0-9_.-]{1,64}$/i.test(name)
    ? ""
    : "用户名只支持英文字母、数字、点、短横线和下划线，最长 64 位。";
}

// Keep redacted technical details separate from the headline.
export function messageSummary(
  text: string,
  fallback = "操作失败，请重试。",
): string {
  if (!text.trim()) return fallback;
  if (/用户名已存在/.test(text))
    return "用户名已存在。若刚刚注册成功，请尝试登录。";
  if (/邀请码.*(不可用|已使用|过期|无效)/.test(text))
    return "邀请码不可用或已过期，请联系邀请人。";
  if (/429|请求.*频繁/.test(text)) return "请求过于频繁，请稍后再试。";
  if (/协议.*目标端口.*授权|目标端口未获授权/.test(text))
    return "请核对账户允许的转发协议和目标端口。";
  if (/本机隧道或路由尚未清理|请重试清理/.test(text))
    return "本机网络清理尚未完成，请重试清理。";
  if (/密码.*不一致|两次输入/.test(text)) return "两次输入的密码不一致。";
  if (/当前密码.*(错误|不正确)/.test(text)) return "当前密码不正确。";
  if (/密码.*(错误|不正确)|用户名.*密码.*(无效|不正确)|凭据.*无效/.test(text))
    return "用户名或密码不正确。";
  if (/401|会话.*失效|会话.*到期/.test(text)) return "登录已失效，请重新登录。";
  if (/403|未授权|没有权限|权限不足/.test(text))
    return "没有使用此功能的权限。";
  if (/额度|达到.*上限|配额/.test(text)) return "可用额度不足。";
  if (/没有.*(健康|可用)节点|暂无可用节点/.test(text))
    return "暂无可用节点，请刷新列表。";
  if (/握手.*失败|WireGuard.*失败|隧道.*失败/.test(text))
    return "无法连接节点，请重试或更换节点。";
  if (/路由.*失败|Windows 错误/.test(text)) return "网络配置失败，请重试。";
  if (/503|502|504|HTTP 5\d\d/.test(text)) return "服务暂不可用，请稍后重试。";
  if (/后台服务|管道|pipe|os error/i.test(text))
    return "无法访问后台服务，请重新启动客户端。";
  if (/timeout|超时/i.test(text)) return "请求超时，请重试。";
  if (/端口转发.*失败|节点应用/.test(text)) return "端口转发失败，请稍后重试。";
  if (
    text.length <= 48 &&
    !/HTTP|endpoint=|json:|<redacted>|peer|\/\/|[{}]/i.test(text)
  )
    return text;
  return fallback;
}

export function p2pSummary(
  message: string,
  enabled: boolean,
  connected: boolean,
): string {
  if (!enabled) return "已关闭直连，使用节点中转";
  if (!connected) return "连接后可查看在线设备";
  if (/设备列表.*(?:失败|不可用)|HTTP|json:/i.test(message))
    return "设备列表暂不可用，正在重试";
  return "直连已开启";
}

export const forwardStateLabel = (state: string): string =>
  ({
    pending: "待处理",
    applying: "启用中",
    active: "已启用",
    error: "异常",
    releasing: "释放中",
    released: "已释放",
    expired: "已过期",
  })[state] ?? "未知状态";

export function updateStateLabel(update: ClientUpdate): string {
  return {
    idle: "尚未检查更新",
    checking: "检查更新中",
    current: "已是最新版本",
    available: "有可用更新",
    downloading: "下载中",
    ready: "可以安装更新",
    error: "检查或下载失败",
  }[update.state];
}
