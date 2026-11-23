export async function onCommand(invocation, api) {
  try {
    const response = await api.services.youdao.translate({
      text: invocation.input, from: 'en', to: 'zh-CHS',
    })
    const title = response.translations[0]
    return { requestId: invocation.requestId, results: [
      { id: 'result', title, defaultAction: { type: 'copyText', text: title } },
    ] }
  } catch (error) {
    return { requestId: invocation.requestId, results: [{ id: 'error', title: error.name }] }
  }
}
