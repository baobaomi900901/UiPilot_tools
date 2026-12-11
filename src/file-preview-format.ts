import type { FileResultKind } from './protocol'

const FILE_SIZE_UNITS = ['B', 'KB', 'MB', 'GB', 'TB'] as const

export function fileType(kind: FileResultKind, name: string): string {
  if (kind === 'folder') return '文件夹'
  const dot = name.lastIndexOf('.')
  if (dot <= 0 || dot === name.length - 1) return '文件'
  const extension = name.slice(dot + 1)
  return extension.length <= 12 ? `${extension.toUpperCase()} 文件` : '文件'
}

export function fileSize(kind: FileResultKind, sizeBytes: string | null): string {
  if (kind === 'folder') return '--'
  if (sizeBytes === null || !/^\d+$/.test(sizeBytes)) return '未知'

  const bytes = BigInt(sizeBytes)
  let unitIndex = 0
  let divisor = 1n
  while (bytes >= divisor * 1024n && unitIndex < FILE_SIZE_UNITS.length - 1) {
    divisor *= 1024n
    unitIndex += 1
  }
  if (unitIndex === 0) return `${bytes} ${FILE_SIZE_UNITS[unitIndex]}`

  const hundredths = (bytes * 100n + divisor / 2n) / divisor
  const whole = hundredths / 100n
  const fraction = (hundredths % 100n).toString().padStart(2, '0').replace(/0+$/, '')
  return `${whole}${fraction ? `.${fraction}` : ''} ${FILE_SIZE_UNITS[unitIndex]}`
}

export function modified(value: string): string {
  const date = new Date(value)
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString()
}
