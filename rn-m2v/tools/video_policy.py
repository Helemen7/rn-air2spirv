"""Write signed build inputs for Chrome's GPU helper and optional user icons.

The sandbox can stat the shared control files, but cannot read their contents.
Record an eligibility bit for each client without including the control lists.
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


def snapshot(path, deny, clients=HELPERS):
    try:
        st = path.lstat()
    except FileNotFoundError:
        return (0, 0, 0, 0, 0, 0)
    if not stat.S_ISREG(st.st_mode) or st.st_size > 32768:
        raise ValueError('unsafe video control file')
    parent = path.parent.lstat()
    if not stat.S_ISDIR(parent.st_mode) or parent.st_dev != st.st_dev:
        raise ValueError('unsafe video control directory')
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
        if (deny or entry.startswith('!')) and entry.lstrip('!').strip() in clients:
            permitted = False
    # Device numbers can change on reboot. Use them only for live comparisons,
    # pinning the directory and file inodes in the signed profile instead.
    current = path.parent.lstat()
    if (current.st_dev, current.st_ino) != (parent.st_dev, parent.st_ino):
        raise ValueError('video control directory changed during build')
    return (parent.st_ino, *version(st)[1:], int(permitted))


def header(root, icon_uid=None, sim_uid=None):
    lines = []
    groups = {'VIDEO': HELPERS}
    if icon_uid is not None:
        if icon_uid < 501 or icon_uid != os.getuid() or os.geteuid() != icon_uid:
            raise ValueError('icon opt-in requires the current login user')
        groups['ICON'] = {'iconservicesagent'}
        lines.append('#define RN_M2V_ICON_UID %d' % icon_uid)
    if sim_uid is not None:
        if sim_uid < 501 or sim_uid != os.getuid() or os.geteuid() != sim_uid:
            raise ValueError('Simulator opt-in requires the current login user')
        groups['SIM'] = {'Simulator', 'SimMetalHost', 'SimRenderServer',
                         'com.apple.CoreSimulator.CoreSimulatorService'}
        lines.append('#define RN_M2V_SIM_UID %d' % sim_uid)
    for kind, clients in groups.items():
        for key, deny in [('deny', True), ('on', False)]:
            fields = snapshot(root / ('rednavi-' + key), deny, clients)
            lines.append('#define RN_%s_%s { %s }' %
                         (kind, key.upper(), ', '.join(str(x) + 'ULL' for x in fields)))
    return '\n'.join(lines) + '\n'


if __name__ == '__main__':
    uid = os.getuid() if os.getenv('RN_M2V_USER_ICONS') == '1' else None
    sim = os.getuid() if os.getenv('RN_M2V_SIMULATOR') == '1' else None
    Path(sys.argv[1]).write_text(header(Path('/Users/Shared'), uid, sim), encoding='ascii')
