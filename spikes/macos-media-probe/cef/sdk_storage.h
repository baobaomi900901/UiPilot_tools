#pragma once
// Installed CEF documents keep their private session key inside this closure.
// Only the storage method uses chunks. Other calls retain their existing limits.
constexpr char kStoragePost[] = R"js(((send, prefixLength) => {
  const PromiseCtor = Promise, slice = Function.call.bind(String.prototype.slice)
  const native = body => new PromiseCtor((resolve, reject) => send(body, resolve, reject))
  const then = Function.call.bind(Promise.prototype.then), parse = JSON.parse
  const operation = 'storage\n', dataOffset = prefixLength + operation.length
  const encode = TextEncoder.prototype.encode.bind(new TextEncoder())
  const decode = TextDecoder.prototype.decode.bind(new TextDecoder('utf-8', {fatal:true}))
  const has = Object.hasOwn, fromCharCode = String.fromCharCode
  const binaryEncode = btoa.bind(globalThis), binaryDecode = atob.bind(globalThis)
  const chunkBytes = 24 * 1024, maxBytes = 5 * 1024 * 1024 + 4096
  let tail = Promise.resolve(), pending = 0
  async function exchange(wire) {
    const prefix = slice(wire, 0, prefixLength), data = encode(slice(wire, dataOffset))
    const post = command => native(prefix + command)
    if (data.length > maxBytes) return '{"error":"InvalidValue"}'
    let ticket
    try {
      let response
      if (data.length <= 4000) response = await native(wire)
      else {
        ticket = parse(await post('storage.begin\n' + data.length))
        for (let offset = 0; offset < data.length; offset += chunkBytes) {
          const chunk = data.subarray(offset, offset + chunkBytes)
          await post('storage.chunk\n' + ticket + '\n' + offset + '\n' + binaryEncode(fromCharCode(...chunk)))
        }
        response = await post('storage.commit\n' + ticket)
        ticket = undefined
      }
      const header = parse(response)
      if (!has(header, 'storageTransfer')) return response
      ticket = header.storageTransfer
      if (!Number.isSafeInteger(header.bytes) || header.bytes <= 0 || header.bytes > maxBytes) throw new Error('InvalidMessage')
      const value = new Uint8Array(header.bytes)
      for (let offset = 0; offset < value.length; offset += chunkBytes) {
        const chunk = binaryDecode(await post('storage.read\n' + ticket + '\n' + offset))
        if (chunk.length !== Math.min(chunkBytes, value.length - offset)) throw new Error('InvalidMessage')
        for (let n = 0; n < chunk.length; n++) value[offset+n] = chunk.charCodeAt(n)
      }
      ticket = undefined
      return decode(value)
    } finally {
      if (ticket !== undefined) { try { await post('storage.abort\n' + ticket) } catch {} }
    }
  }
  return wire => {
    if (slice(wire, prefixLength, dataOffset) !== operation) return native(wire)
    if (pending >= 8) return PromiseCtor.reject(new Error('ExpiredDocument'))
    pending++
    const result = then(tail, () => exchange(wire))
    tail = then(result, () => { pending-- }, () => { pending-- })
    return result
  }
}))js";
