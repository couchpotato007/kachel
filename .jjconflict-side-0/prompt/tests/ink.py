# Prints the columns between the rightmost column that has ink and the right edge of a PNG: 0 when the ink reaches the
# edge. A pixel is ink when it differs from the corner pixel. Reads the PNG itself, so that no image tool is needed.
import sys, zlib, struct
data = open(sys.argv[1], 'rb').read()
pos = 8; idat = b''; w = h = ct = 0
while pos < len(data):
    ln, typ = struct.unpack('>I4s', data[pos:pos+8]); body = data[pos+8:pos+8+ln]; pos += 12 + ln
    if typ == b'IHDR':
        w, h = struct.unpack('>II', body[:8]); ct = body[9]
    elif typ == b'IDAT':
        idat += body
raw = zlib.decompress(idat)
bpp = {0: 1, 2: 3, 4: 2, 6: 4}[ct]
stride = w * bpp
prev = bytearray(stride); i = 0; rows = []
for y in range(h):
    f = raw[i]; line = bytearray(raw[i+1:i+1+stride]); i += 1 + stride
    for x in range(stride):
        a = line[x-bpp] if x >= bpp else 0
        b = prev[x]
        c = prev[x-bpp] if x >= bpp else 0
        if f == 1: line[x] = (line[x] + a) & 255
        elif f == 2: line[x] = (line[x] + b) & 255
        elif f == 3: line[x] = (line[x] + (a + b) // 2) & 255
        elif f == 4:
            p = a + b - c; pa, pb, pc = abs(p-a), abs(p-b), abs(p-c)
            pr = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
            line[x] = (line[x] + pr) & 255
    rows.append(line); prev = line
bg = tuple(rows[0][0:3]); last = -1
for y in range(h):
    for x in range(w):
        if tuple(rows[y][x*bpp:x*bpp+3]) != bg: last = max(last, x)
print(w - 1 - last)
