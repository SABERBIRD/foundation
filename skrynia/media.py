"""Дешеві метадані відео без розбору вмісту: MP4/MOV/3GP — дата створення й тривалість з атома mvhd."""

import struct
from datetime import datetime, timedelta, timezone

EPOCH_1904 = datetime(1904, 1, 1, tzinfo=timezone.utc)


def _atoms(f, start, end):
    pos = start
    while pos + 8 <= end:
        f.seek(pos)
        hdr = f.read(8)
        if len(hdr) < 8:
            return
        size, typ = struct.unpack(">I4s", hdr)
        hsize = 8
        if size == 1:
            size = struct.unpack(">Q", f.read(8))[0]
            hsize = 16
        elif size == 0:
            size = end - pos
        if size < hsize:
            return
        yield typ, pos + hsize, pos + size
        pos += size


def mp4_meta(path) -> dict:
    out = {}
    try:
        with open(path, "rb") as f:
            f.seek(0, 2)
            end = f.tell()
            for typ, body, stop in _atoms(f, 0, end):
                if typ != b"moov":
                    continue
                for t2, b2, _ in _atoms(f, body, stop):
                    if t2 != b"mvhd":
                        continue
                    f.seek(b2)
                    version = f.read(1)[0]
                    f.read(3)
                    if version == 1:
                        created, _mod, scale, dur = struct.unpack(">QQIQ", f.read(28))
                    else:
                        created, _mod, scale, dur = struct.unpack(">IIII", f.read(16))
                    if created > 0:
                        d = EPOCH_1904 + timedelta(seconds=created)
                        if 1990 <= d.year <= 2100:
                            out["created"] = d.astimezone().replace(tzinfo=None).isoformat()
                    if scale:
                        out["duration"] = round(dur / scale, 1)
                    return out
    except (OSError, struct.error, IndexError):
        pass
    return out
