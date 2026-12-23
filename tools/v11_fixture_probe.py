#!/usr/bin/env python3
"""PlumSpirit v1.1 independent fixture oracle (V11-FMT-01/02, FORMAT_EVIDENCE.md).

A second, deliberately simple implementation of the FL Studio .flp event walk and
the Domino .dms zlib + chunk walk. It shares no code with the Rust decoders in
crates/plumspirit_engine/src/interop/ and exists only to cross-check them.
It reads the files read-only and prints one JSON document. Run with `python3 -I`.

    python3 -I tools/v11_fixture_probe.py --flp A.flp --dms B.dms [--dms-temp DIR] > oracle.json

Digests are CRC-32 (zlib.crc32) so the std-only engine can reproduce them with
codec::Crc32; they detect accidental divergence, they are not security hashes.
"""
import argparse, collections, hashlib, json, mmap, os, struct, sys, tempfile, zlib


def sha256(path):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for b in iter(lambda: f.read(1 << 20), b''):
            h.update(b)
    return h.hexdigest()


def probe_flp(path):
    f = open(path, 'rb')
    m = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
    r = {'file_bytes': len(m), 'sha256': sha256(path)}
    if m[:4] != b'FLhd':
        raise SystemExit('not FLhd')
    hl, = struct.unpack_from('<I', m, 4)
    fmt, nch, ppq = struct.unpack_from('<hHH', m, 8)
    p = 8 + hl
    if m[p:p + 4] != b'FLdt':
        raise SystemExit('no FLdt')
    dl, = struct.unpack_from('<I', m, p + 4)
    p += 8
    end = p + dl
    r.update(header_len=hl, format=fmt, channels=nch, ppq=ppq, data_len=dl, data_end_is_eof=(end == len(m)))
    counts = collections.Counter()
    pattern = None
    pats = {}
    playlist = []
    small = {}
    blob_at = {}
    items_raw = None
    while p < end:
        i = m[p]; p += 1
        if i < 64:
            v = m[p]; p += 1
        elif i < 128:
            v, = struct.unpack_from('<H', m, p); p += 2
        elif i < 192:
            v, = struct.unpack_from('<I', m, p); p += 4
        else:
            n = s = 0
            while True:
                b = m[p]; p += 1
                n |= (b & 0x7f) << s; s += 7
                if not b & 0x80:
                    break
            v = (p, n); p += n
            if p > end:
                raise SystemExit('overrun')
        counts[i] += 1
        if i == 65:
            pattern = v
        elif i == 199:
            small['version'] = bytes(m[v[0]:v[0] + v[1]]).rstrip(b'\0').decode('latin1')
        elif i == 156:
            small['tempo_milli_bpm'] = v
        elif i in (17, 18):
            small['timesig_%d' % i] = v
        elif i == 224:
            off, n = v
            if n % 24:
                raise SystemExit('224 not multiple of 24')
            raw = m[off:off + n]
            blob_at.setdefault(pattern, []).append((off, n // 24))
            st = pats.setdefault(pattern, {'notes': 0, 'crc32': 0, 'sum_pos': 0, 'sum_len': 0,
                                           'sum_key': 0, 'sum_vel': 0, 'min_key': 1 << 16, 'max_key': -1,
                                           'max_end': 0, 'rack': collections.Counter(), 'blobs': 0})
            st['blobs'] += 1
            st['crc32'] = zlib.crc32(raw, st['crc32'])
            for (pos, flags, rack, ln, key, grp, fine, u1, rel, mch, pan, vel, mx, my) in struct.iter_unpack('<IHHIHHBBBBBBBB', raw):
                st['notes'] += 1
                st['sum_pos'] += pos; st['sum_len'] += ln; st['sum_key'] += key; st['sum_vel'] += vel
                st['min_key'] = min(st['min_key'], key); st['max_key'] = max(st['max_key'], key)
                st['max_end'] = max(st['max_end'], pos + ln)
                st['rack'][rack] += 1
        elif i == 233:
            off, n = v
            pb = {'bytes': n, 'crc32': zlib.crc32(m[off:off + n])}
            if n % 32 == 0 and items_raw is None:
                items_raw = bytes(m[off:off + n])
            if n % 32 == 0:
                refs = collections.Counter(); rv = []
                pb.update(items=0, sum_pos=0, sum_len=0, offsets_consistent=0, no_offsets=0, max_end=0)
                for (pos, base, idx, ln, rvidx, grp, u1, fl, u2, so, eo) in struct.iter_unpack('<IHHIHHHHIii', m[off:off + n]):
                    pb['items'] += 1; pb['sum_pos'] += pos; pb['sum_len'] += ln
                    pb['max_end'] = max(pb['max_end'], pos + ln)
                    refs[str(idx - base) if idx > base else 'channel'] += 1
                    rv.append(rvidx)
                    if so >= 0 and eo >= 0 and eo - so == ln:
                        pb['offsets_consistent'] += 1
                    if so == -1 and eo == -1:
                        pb['no_offsets'] += 1
                pb['pattern_refs'] = dict(sorted(refs.items()))
                pb['rvidx_min'] = min(rv) if rv else None
                pb['rvidx_max'] = max(rv) if rv else None
                pb['rvidx_distinct'] = len(set(rv))
            playlist.append(pb)
    r['flatten'] = flatten_flp(m, blob_at, items_raw) if items_raw is not None else None
    r['parsed_to'] = p
    r['end_exact'] = (p == end)
    r['events'] = sum(counts.values())
    r['event_counts'] = {str(k): counts[k] for k in sorted(counts)}
    r.update(small)
    for k, st in pats.items():
        st['rack'] = {str(a): b for a, b in sorted(st['rack'].items())}
    r['patterns'] = {str(k): pats[k] for k in sorted(pats)}
    r['note_records'] = sum(s['notes'] for s in pats.values())
    r['playlist_blobs'] = playlist
    return r


def flatten_flp(m, blob_at, items_raw):
    """Independent playlist flattening (V11-FMT-03 oracle): for every pattern clip,
    the notes that start inside its window, at full length, moved to the clip's
    position; velocity 0 -> 1, above 127 -> 127; channel = note colour & 15.
    Order-independent digest per rack channel: sum of CRC-32 over
    (start u64, length u32, key u8, velocity u8, channel u8), modulo 2**64."""
    racks = {}
    pack = struct.Struct('<QIBBB').pack
    crc = zlib.crc32
    total = 0
    for (pos, base, idx, ln, rvidx, grp, u1, fl, u2, so, eo) in struct.iter_unpack('<IHHIHHHHIii', items_raw):
        if idx <= base or (idx - base) not in blob_at:
            continue
        blobs = blob_at[idx - base]
        if len(blobs) != 1:
            raise SystemExit('oracle: multi-blob pattern not supported')
        off, count = blobs[0]
        lo_t = max(so, 0)
        hi_t = lo_t + ln
        if eo >= 0:
            hi_t = min(hi_t, eo)
        a, b = 0, count
        while a < b:  # first record with position >= lo_t (records are sorted; checked below)
            mid = (a + b) // 2
            if struct.unpack_from('<I', m, off + mid * 24)[0] < lo_t:
                a = mid + 1
            else:
                b = mid
        last = -1
        for k in range(a, count):
            (npos, flags, rack, nlen, key, g, fine, x, rel, mch, pan, vel, mx, my) = struct.unpack_from('<IHHIHHBBBBBBBB', m, off + k * 24)
            if npos < last:
                raise SystemExit('oracle: unsorted pattern not supported')
            last = npos
            if npos >= hi_t:
                break
            if key > 127:
                raise SystemExit('oracle: wide key not supported')
            v = 1 if vel == 0 else min(vel, 127)
            ch = mch & 15
            start = pos + npos - lo_t
            st = racks.get(rack)
            if st is None:
                st = racks[rack] = [0, 0, 0, 0, 0, 0, 0]
            st[0] += 1; st[1] += start; st[2] += nlen; st[3] += key; st[4] += v; st[5] += ch
            st[6] = (st[6] + crc(pack(start, nlen, key, v, ch))) & 0xFFFFFFFFFFFFFFFF
            total += 1
    names = ('notes', 'sum_start', 'sum_len', 'sum_key', 'sum_vel', 'sum_ch', 'digest')
    out = {}
    for k, v in sorted(racks.items()):
        d = dict(zip(names, v))
        d['digest'] = str(d['digest'])  # above 2**53: kept as text so no reader rounds it
        out[str(k)] = d
    return {'total': total, 'racks': out}


def probe_dms(path, tmpdir):
    r = {'sha256': sha256(path), 'file_bytes': os.path.getsize(path)}
    with open(path, 'rb') as f:
        head = f.read(22)
        if head[:18] != b'PortalSequenceData':
            raise SystemExit('not DMS')
        declared, = struct.unpack('<I', head[18:22])
        r['declared'] = declared
        d = zlib.decompressobj()
        fd, tmp = tempfile.mkstemp(dir=tmpdir, prefix='dms-oracle-')
        n = 0
        with os.fdopen(fd, 'wb') as out:
            for b in iter(lambda: f.read(1 << 20), b''):
                o = d.decompress(b, max(0, declared + 1 - n) or 1)
                while True:
                    out.write(o); n += len(o)
                    if n > declared:
                        raise SystemExit('inflates past declared size')
                    if not d.unconsumed_tail:
                        break
                    o = d.decompress(d.unconsumed_tail, declared + 1 - n)
            o = d.flush(); out.write(o); n += len(o)
        r.update(inflated=n, zlib_eof=d.eof, trailing_bytes=len(d.unused_data))
    try:
        fo = open(tmp, 'rb')
        m = mmap.mmap(fo.fileno(), 0, access=mmap.ACCESS_READ)
        N = len(m)

        def kids(a, b):
            p = a
            while p < b:
                if p + 6 > b:
                    raise SystemExit('truncated header at %d' % p)
                i, l = struct.unpack_from('<HI', m, p)
                if p + 6 + l > b:
                    raise SystemExit('chunk overrun at %d' % p)
                yield i, l, p + 6
                p += 6 + l

        root = collections.Counter()
        tracks = []
        for i, l, p in kids(0, N):
            root[i] += 1
            if i == 1002:
                r['ppq'] = struct.unpack_from('<H', m, p)[0]
            if i != 1003:
                continue
            t = {'notes': 0, 'crc32': 0, 'sum_pos': 0, 'sum_gate': 0, 'sum_key': 0, 'sum_vel': 0,
                 'max_end': 0, 'nonmonotonic': 0, 'children': collections.Counter(), 'props': {}}
            last = -1
            for ci, cl, cp in kids(p, p + l):
                t['children'][ci] += 1
                if ci == 2001:
                    fields = {a: m[c:c + b] for a, b, c in kids(cp, cp + cl)}
                    if set(fields) != {1001, 2001, 2002, 2003}:
                        raise SystemExit('unexpected note layout')
                    pos = int.from_bytes(fields[1001], 'little'); key = fields[2001][0]
                    vel = fields[2002][0]; gate = int.from_bytes(fields[2003], 'little')
                    t['crc32'] = zlib.crc32(struct.pack('<IBBI', pos, key, vel, gate), t['crc32'])
                    t['notes'] += 1; t['sum_pos'] += pos; t['sum_gate'] += gate
                    t['sum_key'] += key; t['sum_vel'] += vel; t['max_end'] = max(t['max_end'], pos + gate)
                    if pos < last:
                        t['nonmonotonic'] += 1
                    last = pos
                elif ci < 2000 and cl <= 64:
                    t['props'][str(ci)] = bytes(m[cp:cp + cl]).hex()
            t['children'] = {str(a): b for a, b in sorted(t['children'].items())}
            tracks.append(t)
        r['root_counts'] = {str(k): root[k] for k in sorted(root)}
        r['tracks'] = tracks
        r['note_containers'] = sum(t['notes'] for t in tracks)
        m.close(); fo.close()
    finally:
        os.unlink(tmp)
    return r


if __name__ == '__main__':
    ap = argparse.ArgumentParser()
    ap.add_argument('--flp'); ap.add_argument('--dms'); ap.add_argument('--dms-temp', default=None)
    a = ap.parse_args()
    out = {'tool': 'v11_fixture_probe.py', 'python': sys.version.split()[0]}
    if a.flp:
        out['flp'] = probe_flp(a.flp)
    if a.dms:
        out['dms'] = probe_dms(a.dms, a.dms_temp)
    json.dump(out, sys.stdout, indent=1, sort_keys=True)
