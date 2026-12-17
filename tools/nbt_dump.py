import sys, struct, json

def read_nbt(data):
    pos = 0
    def u8():
        nonlocal pos; v = data[pos]; pos += 1; return v
    def i16():
        nonlocal pos; v = struct.unpack('>h', data[pos:pos+2])[0]; pos += 2; return v
    def i32():
        nonlocal pos; v = struct.unpack('>i', data[pos:pos+4])[0]; pos += 4; return v
    def i64():
        nonlocal pos; v = struct.unpack('>q', data[pos:pos+8])[0]; pos += 8; return v
    def f32():
        nonlocal pos; v = struct.unpack('>f', data[pos:pos+4])[0]; pos += 4; return v
    def f64():
        nonlocal pos; v = struct.unpack('>d', data[pos:pos+8])[0]; pos += 8; return v
    def string():
        nonlocal pos; n = struct.unpack('>H', data[pos:pos+2])[0]; pos += 2; v = data[pos:pos+n].decode('utf-8', 'replace'); pos += n; return v
    def payload(t):
        nonlocal pos
        if t == 1: v = struct.unpack('>b', data[pos:pos+1])[0]; pos += 1; return v
        if t == 2: return i16()
        if t == 3: return i32()
        if t == 4: return i64()
        if t == 5: return f32()
        if t == 6: return f64()
        if t == 7:
            n = i32(); v = bytes(data[pos:pos+n]); pos += n; return v
        if t == 8: return string()
        if t == 9:
            et = u8(); n = i32(); return [payload(et) for _ in range(n)]
        if t == 10:
            d = {}
            while True:
                tt = u8()
                if tt == 0: return d
                name = string()
                d[name] = payload(tt)
        if t == 11:
            n = i32(); return [i32() for _ in range(n)]
        if t == 12:
            n = i32(); return [i64() for _ in range(n)]
        raise ValueError(t)
    root_type = u8()
    assert root_type == 10
    root_name = string()
    return payload(10)

if __name__ == '__main__':
    d = read_nbt(open(sys.argv[1],'rb').read())
    def summarize(v, depth=0, maxdepth=2):
        if isinstance(v, dict):
            return {k: summarize(x, depth+1, maxdepth) if depth < maxdepth else type(x).__name__ + (f'({len(x)})' if hasattr(x,'__len__') else '') for k, x in list(v.items())[:40]}
        if isinstance(v, list):
            return f'list({len(v)})' + (f' first={summarize(v[0], depth+1, maxdepth)}' if v else '')
        if isinstance(v, bytes):
            return f'bytes({len(v)})'
        return v
    print(json.dumps(summarize(d), indent=1)[:6000])
