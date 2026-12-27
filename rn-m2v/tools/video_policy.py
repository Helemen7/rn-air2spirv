"""Write signed build inputs for Chrome's GPU helper.

The sandbox can stat the shared control files, but cannot read their contents.
Record only a narrow Chrome eligibility decision, not other processes' names.
A replaced, edited or inaccessible control file invalidates this decision.
"""
import os
from pathlib import Path
import stat
import sys

HELPERS = {"Google Chrome Helper", "Google Chrome Helper (GPU)",
           "Google Chrome Helper (Aperitif)", "Google Chrome Helper (Aperitif GPU)"}


def version(st):
    return (st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns)


def snapshot(path, deny):
    try:
        st = path.lstat()
    except FileNotFoundError:
        return (0, 0, 0, 0, 0, 0)
    if not stat.S_ISREG(st.st_mode) or st.st_size > 32768:
        raise ValueError('unsafe video control file')
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, 'rb') as f:
        if version(os.fstat(fd)) != version(st):
            raise ValueError('video control changed during build')
        data = f.read(32769)
    if version(path.lstat()) != version(st) or len(data) != st.st_size or b'\x00' in data:
        raise ValueError('invalid or changing video control')
    permitted = True
    for line in data.decode('utf-8').splitlines():
        entry = line.partition('#')[0].strip()
        if not entry:
            continue
        if entry == '!' or len(entry.encode()) > 127:
            raise ValueError('invalid entry in video control')
        if (deny or entry.startswith('!')) and entry.lstrip('!').strip() in HELPERS:
            permitted = False
    return (*version(st), int(permitted))


def header(root):
    lines = []
    for key, deny in [('deny', True), ('on', False)]:
        fields = snapshot(root / ('rednavi-' + key), deny)
        lines.append('#define RN_VIDEO_%s { %s }' %
                     (key.upper(), ', '.join(str(x) + 'ULL' for x in fields)))
    return '\n'.join(lines) + '\n'


if __name__ == '__main__':
    Path(sys.argv[1]).write_text(header(Path('/Users/Shared')), encoding='ascii')
