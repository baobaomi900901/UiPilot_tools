#pragma once
// Fixed offline checks for the unmodified Workbench UI, available only to the isolated QA driver.
constexpr char kWorkbenchActions[] = R"js((async () => {
  const ui = id => document.getElementById(id), storage = window.uipilotPluginWindow.storage
  const wait = async condition => {
    for(let n=0;n<320;n++) { if(condition()) return; await new Promise(r=>setTimeout(r,50)) }
    throw Error()
  }
  let result = 'failed'
  try {
    const text = JSON.stringify({text:'x'.repeat(7500), test:true})
    ui('input').value = text; ui('input').dispatchEvent(new Event('input',{bubbles:true}))
    ui('format').click()
    await wait(()=>ui('output').value===JSON.stringify(JSON.parse(text),null,2))
    ui('save').click()
    await wait(()=>ui('status').textContent.includes('已保存 · 版本 1'))
    ui('reload').click()
    await wait(()=>ui('status').textContent.includes('已重新读取版本 1') && ui('input').value===text)
    ui('import').click()
    await wait(()=>ui('status').textContent.includes('读取文本文件权限不可用') && ui('input').value===text)
    result='actionsAndDenial'
  } finally { await storage.set('qa.workbench',result) }
})())js";
constexpr char kWorkbenchImport[] = R"js((async () => {
  const ui=id=>document.getElementById(id), storage=window.uipilotPluginWindow.storage
  let result='failed'
  try {
    const before=ui('input').value
    if(!before || JSON.parse(before).text!=='x'.repeat(7500)) throw Error()
    ui('import').click()
    for(let n=0;n<500;n++) {
      if(ui('status').textContent.includes('已取消导入') && ui('input').value===before) {
        result='sheetCancelled';break
      }
      await new Promise(r=>setTimeout(r,50))
    }
  } finally { await storage.set('qa.workbench',result) }
})())js";
