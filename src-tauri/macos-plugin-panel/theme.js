// Included immediately before a current Panel or Window update handler is invoked.
{
  const style = document.documentElement.style
  const colors = update.theme === 'dark'
    ? ['#07080a', '#0d0d0d', '#f4f4f6', '#9c9c9d', '#242728', '#ffffff', '#ff6161']
    : ['#f7f7f8', '#ffffff', '#171719', '#6f6f74', '#d9d9dc', '#18191a', '#c62828']
  const names = ['background', 'surface', 'text', 'text-muted', 'border', 'accent', 'danger']
  names.forEach((name, index) => style.setProperty('--uipilot-color-' + name, colors[index]))
  style.setProperty('--uipilot-font-family', "Inter, 'Microsoft YaHei UI', system-ui, sans-serif")
}
