// get the system os
// according to UA
export default function getSystem() {
  const ua = navigator.userAgent
  const platform = OS_PLATFORM

  if (ua.includes('Mac OS X') || platform === 'darwin') return 'macos'

  if (/win64|win32/i.test(ua) || platform === 'win32') return 'windows'

  // [鸿蒙化] ArkWeb UA 含 Linux 字样，须在 linux 判定前优先识别
  if (platform === 'openharmony' || /openharmony|harmonyos/i.test(ua)) {
    return 'linux'
  }

  if (/linux/i.test(ua)) return 'linux'

  return 'unknown'
}
