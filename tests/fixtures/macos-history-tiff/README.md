# macOS TIFF history samples

These are synthetic 5 × 3 images emitted by AppKit on a unique named pasteboard. The two Device RGB fixtures use four 8-bit samples per pixel. The straight-alpha fixture stores RGBA (27, 58, 99, 127). The associated-alpha fixture stores (13, 29, 49, 127), which converts to (26, 58, 98, 127) after rounding. The Display P3 fixture contains premultiplied channels and a system ICC profile. The corresponding p3-to-srgb fixture is the native ColorSync output, providing an independent pixel reference for conversion. Tests rebind the embedded profile bytes to the current OS built-ins when exercising the runtime and mutate one byte for the unknown-profile case.

The two palette fixtures compare 15 native Display P3 and ColorSync-converted sRGB pixels with saturated colors and varying alpha.
