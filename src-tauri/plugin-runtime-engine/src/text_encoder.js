// QuickJS provides typed arrays but no Web TextEncoder. Package modules use it for SDK byte budgets.
if (typeof globalThis.TextEncoder === 'undefined') {
  class TextEncoder {
    get encoding() { return 'utf-8' }
    encode(input = '') {
      const text = String(input)
      const output = new Uint8Array(text.length * 3)
      const { written } = this.encodeInto(text, output)
      return output.slice(0, written)
    }
    encodeInto(input, destination) {
      const text = String(input)
      if (!(destination instanceof Uint8Array)) throw new TypeError('expected Uint8Array')
      let read = 0, written = 0
      while (read < text.length) {
        let scalar = text.codePointAt(read)
        const units = scalar > 0xffff ? 2 : 1
        if (scalar >= 0xd800 && scalar <= 0xdfff) scalar = 0xfffd
        const length = scalar < 0x80 ? 1 : scalar < 0x800 ? 2 : scalar < 0x10000 ? 3 : 4
        if (written + length > destination.length) break
        for (let i = length - 1; i > 0; i--) {
          destination[written + i] = 0x80 | (scalar & 0x3f)
          scalar >>= 6
        }
        destination[written] = [0, 0, 0xc0, 0xe0, 0xf0][length] | scalar
        written += length
        read += units
      }
      return { read, written }
    }
  }
  Object.defineProperty(globalThis, 'TextEncoder', { value: TextEncoder, configurable: true, writable: true })
}
