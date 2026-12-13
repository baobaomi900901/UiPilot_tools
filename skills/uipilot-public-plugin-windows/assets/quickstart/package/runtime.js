const encoder = new TextEncoder()
const bytes = text => encoder.encode(text).length

export async function onCommand({ requestId, input }) {
  const info = title => ({ requestId, results: [{ id: 'status', title, actions: [] }] })
  if (!input || /[\u0000\uD800-\uDFFF]/u.test(input)) return info('请输入有效文本')

  const upper = input.toUpperCase()
  if (bytes(input) > 16384 || bytes(upper) > 16384) return info('文本过长，请缩短后重试')

  const result = {
    id: 'uppercase',
    title: '大写结果',
    detail: upper,
    defaultActionId: 'copy-upper',
    actions: [
      { id: 'copy-upper', title: '复制大写文本', type: 'copyText', text: upper },
      { id: 'copy-original', title: '复制原文', type: 'copyText', text: input },
    ],
  }
  const reply = { requestId, results: [result] }
  // 整条响应也有限额，JSON 转义后可能超过各字段的原始字节数。
  return bytes(JSON.stringify(reply)) <= 65536 ? reply : info('结果过大，请缩短后重试')
}

// resultActions 要求导出 onAction。两项复制均由宿主执行，插件没有可调用的 Runtime 动作。
export async function onAction() {
  throw new Error('Unsupported action')
}
